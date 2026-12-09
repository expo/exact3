//! First-party `@exact/*` package resolution from exported `ModuleSchema`
//! declarations (LLP 1172.008 E3, E7, E14).

use exact_runner::{Dispatch, Outcome, Reply, Response, Runner, Value, Work};
use serde_json::{json, Value as Json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

struct App(PathBuf);

impl App {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "exact-standard-modules-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, text: &str) -> PathBuf {
        let path = self.0.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, text).unwrap();
        path
    }

    fn grant(&self, packages: &[&str], grants: &[&str]) {
        self.write("app.json", &json!({"app": {"id": "example.modules", "name": "Modules"}, "packages": packages, "grants": grants}).to_string());
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_contract"))
            .arg("build")
            .args(args)
            .current_dir(&self.0)
            .output()
            .expect("contract build")
    }

    fn run_with_sdk_root(&self, sdk_root: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_contract"))
            .arg("build")
            .args(args)
            .env("EXACT_ROOT", sdk_root)
            .current_dir(&self.0)
            .output()
            .expect("contract build")
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn diagnostics(output: &Output, code: i32) -> Vec<Json> {
    assert_eq!(
        output.status.code(),
        Some(code),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: Json = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "expected JSON diagnostics: {e}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    parsed.as_array().cloned().unwrap_or_default()
}

struct NoData;
impl exact_runner::DataSource for NoData {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, exact_runner::DataError> {
        Err(exact_runner::DataError::UnknownSource(source.into()))
    }
}

fn pump<D: exact_runner::DataSource>(r: &mut Runner<D>) {
    let mut parked = Vec::new();
    for _ in 0..8 {
        let outs = r.take_requests();
        let released = r.release_work();
        if outs.is_empty() && released.is_empty() && r.apply_announced().0.is_empty() {
            return;
        }
        for out in outs {
            let dispatch = match out.request.continuation {
                Some(token) => {
                    parked.push((token, out.ticket));
                    r.dispatch_work(token)
                }
                None => r.native_work(&out.request),
            };
            run_dispatch(r, out.ticket, dispatch);
        }
        for (token, dispatch) in released {
            let ticket = parked.iter().find(|(t, _)| *t == token).expect("parked").1;
            run_dispatch(r, ticket, dispatch);
        }
    }
}

fn run_dispatch<D: exact_runner::DataSource>(r: &mut Runner<D>, ticket: u64, dispatch: Dispatch) {
    let outcome = match dispatch {
        Dispatch::Run(Work::Now(work)) => work(),
        Dispatch::Run(Work::Later(work)) => {
            let (tx, rx) = std::sync::mpsc::channel();
            work(Reply::new(move |o| tx.send(o).unwrap()));
            rx.recv().unwrap()
        }
        _ => return,
    };
    let _ = r.fulfill(ticket, outcome);
}

const CLIPBOARD_APP: &str = r#"use readText, writeText, ClipboardText from "@exact/clipboard"

component App
  mutation pasted as shape ClipboardText
  action copy
    writeText(text="hello from exact")
  action paste
    send pasted = readText()
  view
    column
      button press=copy testId="copy"
        text "Copy"
      button press=paste testId="paste"
        text "Paste"
      match pasted
        case some(r)
          match r.text
            case some(t)
              text testId="pasted" t
            case none
              text testId="pasted" "empty"
        case none
          text testId="pasted" "unread"
"#;

#[test]
fn clipboard_operations_compile_record_slice_and_run_on_hostless_runner() {
    let app = App::new("clipboard");
    app.grant(
        &["@exact/clipboard"],
        &["clipboard.read", "clipboard.write"],
    );
    let path = app.write("app.contract", CLIPBOARD_APP);
    let errs = diagnostics(&app.run(&["app.contract", "--json", "-o", "app.plan"]), 0);
    assert!(errs.is_empty(), "{errs:?}");
    assert!(app.0.join("app.plan").is_file());

    let (plan, _) = contract::compile_path_all(&path, false).expect("compile clipboard");
    let declared_ops: Vec<&str> = plan.modules.iter().map(|m| plan.str(m.declared)).collect();
    assert_eq!(declared_ops, vec!["readText", "writeText"]);
    assert_eq!(
        contract::reached_module_slices(&plan),
        vec![("@exact/clipboard".into(), "core".into())]
    );

    let mut runner = Runner::boot(
        plan,
        NoData,
        exact_kernel::Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .expect("boot clipboard runner");
    let calls: Arc<Mutex<Vec<Json>>> = Arc::default();
    let held: Arc<Mutex<Option<String>>> = Arc::default();
    let seen = calls.clone();
    let board = held.clone();
    runner.native_slot().host(Some(Arc::new(move |body, reply| {
        let req: Json = serde_json::from_slice(&body).unwrap();
        seen.lock().unwrap().push(req.clone());
        let response = match req["send"].as_str() {
            Some("writeText") => {
                *board.lock().unwrap() = req["args"]["text"].as_str().map(str::to_owned);
                json!(null)
            }
            Some("readText") => json!({ "text": *board.lock().unwrap() }),
            other => panic!("unexpected clipboard op: {other:?}"),
        };
        reply.send(Outcome::Response(Response {
            status: 200,
            headers: Vec::new(),
            body: response.to_string().into_bytes(),
        }));
    })));
    runner.listen(Arc::new(|| {}));
    runner.bind_extensions(&["clipboard"], &[]);

    runner.act("copy", Vec::new()).unwrap();
    pump(&mut runner);
    runner.act("paste", Vec::new()).unwrap();
    pump(&mut runner);

    let recorded = calls.lock().unwrap();
    assert_eq!(recorded.len(), 2, "{recorded:?}");
    assert_eq!(recorded[0]["extension"], "clipboard");
    assert_eq!(recorded[0]["send"], "writeText");
    assert_eq!(recorded[0]["args"]["text"], "hello from exact");
    assert_eq!(recorded[1]["extension"], "clipboard");
    assert_eq!(recorded[1]["send"], "readText");

    let slot = format!("{:?}", runner.slot("pasted"));
    assert!(
        slot.contains("hello from exact"),
        "expected pasted mutation slot to hold clipboard text, got {slot}"
    );
}

fn network_wire_types(plan: &exact_plan::Plan) -> (Vec<String>, bool) {
    use exact_plan::TypeKind;
    let network = plan
        .sources
        .iter()
        .find(|source| plan.str(source.name).ends_with("getNetwork"))
        .unwrap();
    let record = plan.type_(network.ty);
    let field = |name| {
        let field = record
            .fields
            .iter()
            .map(|f| plan.field(f))
            .find(|f| plan.str(f.name) == name)
            .unwrap();
        plan.type_(field.ty)
    };
    let connection = field("connection");
    let values = connection
        .fields
        .iter()
        .map(|f| plan.str(plan.field(f).name).to_owned())
        .collect();
    let reachable = field("isInternetReachable");
    let optional_bool = reachable.kind == TypeKind::Option
        && reachable
            .elem
            .is_some_and(|ty| plan.type_(ty).kind == TypeKind::Bool);
    (values, optional_bool)
}

#[test]
fn device_operations_compile_with_shapes_enums_optionals_and_run_on_double() {
    let app = App::new("device");
    app.grant(&["@exact/device"], &[]);
    let path = app.write(
        "app.contract",
        r#"use getInfo, getNetwork, DeviceInfo, NetworkState from "@exact/device"

component App
  mutation info as shape DeviceInfo
  mutation net as shape NetworkState
  action loadInfo
    send info = getInfo()
  action loadNet
    send net = getNetwork()
  view
    column
      match info
        case some(d)
          text testId="os" d.os
        case none
          text testId="os" "none"
      match net
        case some(n)
          text testId="conn" n.connection
        case none
          text testId="conn" "none"
"#,
    );
    let (plan, _) = contract::compile_path_all(&path, false).expect("compile device");
    assert_eq!(
        contract::reached_module_slices(&plan),
        vec![("@exact/device".into(), "core".into())]
    );

    let expected = ["unknown", "none", "wifi", "cellular", "ethernet"].map(str::to_owned);
    assert_eq!(network_wire_types(&plan), (expected.to_vec(), true));

    let sdk = App::new("network-wire-seed");
    sdk.write("contract/cli/Cargo.toml", "");
    let declaration = std::fs::read_to_string(
        contract::root::sdk_root().join("modules/registry/declarations/device.json"),
    )
    .unwrap();
    for (field, wrong_type, enum_present, optional_present) in [
        ("connection", "string", false, true),
        ("isInternetReachable", "bool", true, false),
    ] {
        let mut seed: Json = serde_json::from_str(&declaration).unwrap();
        seed["shapes"]["NetworkState"][field]["type"] = json!(wrong_type);
        sdk.write(
            "modules/registry/declarations/device.json",
            &seed.to_string(),
        );
        assert!(diagnostics(
            &app.run_with_sdk_root(&sdk.0, &["app.contract", "--json", "-o", "seed.plan"]),
            0
        )
        .is_empty());
        let mutated =
            exact_plan::Plan::decode(&std::fs::read(app.0.join("seed.plan")).unwrap()).unwrap();
        let (values, optional_bool) = network_wire_types(&mutated);
        assert_eq!(values == expected, enum_present);
        assert_eq!(optional_bool, optional_present);
    }

    let mut runner = Runner::boot(
        plan,
        NoData,
        exact_kernel::Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .expect("boot device runner");
    runner.native_slot().host(Some(Arc::new(|body, reply| {
        let req: Json = serde_json::from_slice(&body).unwrap();
        let response = match req["send"].as_str() {
            Some("getInfo") => json!({
                "os": "iOS",
                "arch": "arm64",
                "logicalCpus": 6
            }),
            Some("getNetwork") => json!({
                "connection": "wifi",
                "isInternetReachable": true,
                "saveData": false
            }),
            other => panic!("unexpected device op: {other:?}"),
        };
        reply.send(Outcome::Response(Response {
            status: 200,
            headers: Vec::new(),
            body: response.to_string().into_bytes(),
        }));
    })));
    runner.listen(Arc::new(|| {}));
    runner.bind_extensions(&["device"], &[]);

    runner.act("loadInfo", Vec::new()).unwrap();
    runner.act("loadNet", Vec::new()).unwrap();
    pump(&mut runner);

    assert!(format!("{:?}", runner.slot("info")).contains("arm64"));
    assert!(format!("{:?}", runner.slot("net")).contains("wifi"));
}

#[test]
fn multi_slice_packages_record_only_reached_slices_and_enforce_bounds() {
    let app = App::new("multi-slice");
    let path = app.write(
        "app.contract",
        r#"use scheduleLocal from "@exact/notifications"
use registerSync from "@exact/background"

component App
  mutation synced as shape bool
  action remind
    scheduleLocal(id="tea", title="Tea")
  action sync
    send synced = registerSync(taskId="refresh", minIntervalMs=60000, unmetered=true)
  view
    column
      button press=remind testId="remind"
        text "Remind"
      button press=sync testId="sync"
        text "Sync"
"#,
    );
    let (plan, _) = contract::compile_path_all(&path, false).expect("compile multi-slice");
    // Only reached slices are recorded: `local` (not `push`) and `sync` (not `transfer`).
    assert_eq!(
        contract::reached_module_slices(&plan),
        vec![
            ("@exact/background".into(), "sync".into()),
            ("@exact/notifications".into(), "local".into()),
        ]
    );
    assert_eq!(plan.modules.len(), 2);

    let mut runner = Runner::boot(
        plan,
        NoData,
        exact_kernel::Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .expect("boot multi-slice runner");
    let calls: Arc<Mutex<Vec<Json>>> = Arc::default();
    let seen = calls.clone();
    runner.native_slot().host(Some(Arc::new(move |body, reply| {
        let req: Json = serde_json::from_slice(&body).unwrap();
        seen.lock().unwrap().push(req.clone());
        let body = if req["send"] == "registerSync" {
            b"true".to_vec()
        } else {
            b"null".to_vec()
        };
        reply.send(Outcome::Response(Response {
            status: 200,
            headers: Vec::new(),
            body,
        }));
    })));
    runner.listen(Arc::new(|| {}));
    runner.bind_extensions(&["notifications", "background"], &[]);
    runner.act("remind", Vec::new()).unwrap();
    runner.act("sync", Vec::new()).unwrap();
    pump(&mut runner);

    let recorded = calls.lock().unwrap();
    assert_eq!(recorded.len(), 2, "{recorded:?}");
    assert_eq!(recorded[0]["extension"], "notifications");
    assert_eq!(recorded[0]["send"], "scheduleLocal");
    assert_eq!(recorded[0]["args"]["id"], "tea");
    assert_eq!(recorded[0]["args"]["title"], "Tea");
    assert_eq!(recorded[1]["extension"], "background");
    assert_eq!(recorded[1]["send"], "registerSync");
    assert_eq!(recorded[1]["args"]["taskId"], "refresh");
    assert_eq!(recorded[1]["args"]["minIntervalMs"].as_f64(), Some(60000.0));
    assert_eq!(recorded[1]["args"]["unmetered"], true);
    assert!(format!("{:?}", runner.slot("synced")).contains("Bool(true)"));

    // Schema `Int { min: Some(15000) }` refuses literal minIntervalMs below floor.
    let bad_bound = app.write(
        "bad_bound.contract",
        r#"use registerSync from "@exact/background"
component App
  mutation synced as shape bool
  action sync
    send synced = registerSync(taskId="refresh", minIntervalMs=1000)
  view
    text "bad"
"#,
    );
    let errs = contract::compile_path_all(&bad_bound, false)
        .err()
        .expect("minIntervalMs below 15000 must be refused");
    assert!(
        errs.iter().any(|e| e.id == "contract-module-bound"),
        "expected contract-module-bound, got: {errs:?}"
    );
}

#[test]
fn seeded_missing_exported_declaration_refuses_with_standard_unavailable() {
    let app = App::new("seed-missing-clipboard");
    app.write("app.contract", CLIPBOARD_APP);

    app.write(
        "node_modules/@exact/clipboard/package.json",
        r#"{"name":"@exact/clipboard","exports":"./exact.json"}"#,
    );
    app.write(
        "node_modules/@exact/clipboard/exact.json",
        include_str!("../../../modules/registry/declarations/clipboard.json"),
    );

    // Copy the declarations to an isolated SDK without clipboard.json.
    let seed_root = app.0.join("sdk-seed");
    std::fs::create_dir_all(seed_root.join("contract/cli")).unwrap();
    std::fs::write(
        seed_root.join("contract/cli/Cargo.toml"),
        "[package]\nname = \"contract\"\n",
    )
    .unwrap();
    let dst_decls = seed_root.join("modules/registry/declarations");
    std::fs::create_dir_all(&dst_decls).unwrap();
    let src_decls = contract::root::sdk_root().join("modules/registry/declarations");
    for entry in std::fs::read_dir(&src_decls).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name != "clipboard.json" {
            std::fs::copy(entry.path(), dst_decls.join(name)).unwrap();
        }
    }

    let errs = diagnostics(
        &app.run_with_sdk_root(&seed_root, &["app.contract", "--json", "-o", "app.plan"]),
        1,
    );
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert_eq!(errs[0]["id"], "contract-use-standard-unavailable");
    assert!(
        errs[0]["message"]
            .as_str()
            .unwrap()
            .contains("@exact/clipboard"),
        "{errs:?}"
    );
    assert!(!app.0.join("app.plan").exists());

    app.write(
        "app.contract",
        "component App\n  view\n    text \"Clipboard\"\n",
    );
    app.write(
        "app.ts",
        r#"import { readText } from "@exact/clipboard";
export const read = () => readText();
"#,
    );
    let errs = diagnostics(
        &app.run_with_sdk_root(&seed_root, &["app.contract", "--json", "-o", "app.plan"]),
        1,
    );
    assert_eq!(errs[0]["id"], "contract-use-standard-unavailable");
    assert!(!app.0.join("app.plan").exists());
}

#[test]
fn five_named_refusals_for_first_party_packages() {
    let app = App::new("five-refusals");

    // 1. Package not in registry.
    app.write(
        "r1_missing_pkg.contract",
        "use anything from \"@exact/no-such-package\"\ncomponent App\n  view\n    text \"x\"\n",
    );
    let errs = diagnostics(&app.run(&["r1_missing_pkg.contract", "--json"]), 1);
    assert_eq!(
        errs[0]["id"], "contract-use-standard-unavailable",
        "{errs:?}"
    );

    // 2. Operation the package does not declare.
    app.grant(
        &["@exact/clipboard"],
        &["clipboard.read", "clipboard.write"],
    );
    app.write(
        "r2_unknown_op.contract",
        "use bogusOp from \"@exact/clipboard\"\ncomponent App\n  view\n    text \"x\"\n",
    );
    let errs = diagnostics(&app.run(&["r2_unknown_op.contract", "--json"]), 1);
    assert_eq!(errs[0]["id"], "contract-use-unknown", "{errs:?}");
    let msg = errs[0]["message"].as_str().unwrap();
    assert!(
        msg.contains("readText") && msg.contains("writeText"),
        "{msg}"
    );

    // 3a. Wrong argument type.
    app.write(
        "r3a_wrong_arg_type.contract",
        "use writeText from \"@exact/clipboard\"\ncomponent App\n  action go\n    writeText(text=42)\n  view\n    text \"x\"\n",
    );
    let errs = diagnostics(&app.run(&["r3a_wrong_arg_type.contract", "--json"]), 1);
    assert!(
        errs.iter().any(|e| e["id"] == "type-argument"),
        "expected type-argument, got: {errs:?}"
    );

    // 3b. Unknown argument name and missing required argument.
    app.write(
        "r3b_wrong_arg_name.contract",
        "use writeText from \"@exact/clipboard\"\ncomponent App\n  action go\n    writeText(body=\"hi\")\n  view\n    text \"x\"\n",
    );
    let errs = diagnostics(&app.run(&["r3b_wrong_arg_name.contract", "--json"]), 1);
    assert!(
        errs.iter().any(|e| e["id"] == "contract-module-argument"),
        "expected contract-module-argument, got: {errs:?}"
    );

    // 3c. Result of wrong shape.
    app.write(
        "r3c_wrong_result_shape.contract",
        "use readText from \"@exact/clipboard\"\ncomponent App\n  mutation pasted as shape string\n  action paste\n    send pasted = readText()\n  view\n    text \"x\"\n",
    );
    let errs = diagnostics(&app.run(&["r3c_wrong_result_shape.contract", "--json"]), 1);
    assert_eq!(errs[0]["id"], "contract-module-answers", "{errs:?}");
    assert!(
        errs[0]["message"]
            .as_str()
            .unwrap()
            .contains("ClipboardText"),
        "{errs:?}"
    );

    // 4a. Stream used from Contract.
    app.grant(&["@exact/device"], &[]);
    app.write(
        "r4a_stream.contract",
        "use networkChanges from \"@exact/device\"\ncomponent App\n  view\n    text \"x\"\n",
    );
    let errs = diagnostics(&app.run(&["r4a_stream.contract", "--json"]), 1);
    assert_eq!(
        errs[0]["id"], "contract-module-stream-unsupported",
        "{errs:?}"
    );
    assert!(
        errs[0]["message"]
            .as_str()
            .unwrap()
            .contains("not admitted from Contract in this slice"),
        "{errs:?}"
    );

    // 4b. View used from Contract.
    app.grant(&["@exact/webview"], &[]);
    app.write(
        "r4b_view.contract",
        "use WebView from \"@exact/webview\"\ncomponent App\n  view\n    text \"x\"\n",
    );
    let errs = diagnostics(&app.run(&["r4b_view.contract", "--json"]), 1);
    assert_eq!(
        errs[0]["id"], "contract-module-view-unsupported",
        "{errs:?}"
    );
    assert!(
        errs[0]["message"]
            .as_str()
            .unwrap()
            .contains("not admitted from Contract in this slice"),
        "{errs:?}"
    );

    // 5. Target refusal (`@exact/local-auth` refused on `web`, accepted on `ios`).
    app.write("app.json", r#"{"app":{"id":"example.auth","name":"Auth"},"packages":["@exact/local-auth"],"grants":["local-auth"],"apple":{"permissions":{"NSFaceIDUsageDescription":"Unlock the vault."}}}"#);
    let auth_path = app.write(
        "r5_local_auth.contract",
        r#"use authenticate from "@exact/local-auth"

component App
  mutation authed as shape bool
  action unlock
    send authed = authenticate(reason="Unlock vault")
  view
    button press=unlock testId="unlock"
      text "Unlock"
"#,
    );
    let errs = diagnostics(
        &app.run(&[
            "r5_local_auth.contract",
            "--target",
            "web",
            "--json",
            "-o",
            "web.plan",
        ]),
        1,
    );
    assert_eq!(
        errs[0]["id"], "contract-module-target-unsupported",
        "{errs:?}"
    );
    assert!(
        errs[0]["message"]
            .as_str()
            .unwrap()
            .contains("Use @exact/passkeys for browser user verification."),
        "{errs:?}"
    );
    assert!(!app.0.join("web.plan").exists());

    // Supported target succeeds via both CLI and library API.
    let errs = diagnostics(
        &app.run(&[
            "r5_local_auth.contract",
            "--target",
            "ios",
            "--json",
            "-o",
            "ios.plan",
        ]),
        0,
    );
    assert!(errs.is_empty(), "{errs:?}");
    assert!(app.0.join("ios.plan").is_file());
    let plan = exact_plan::Plan::decode(&std::fs::read(app.0.join("ios.plan")).unwrap()).unwrap();
    assert_eq!(
        contract::reached_module_slices(&plan),
        vec![("@exact/local-auth".into(), "core".into())]
    );
    let (auth_plan, map) =
        contract::compile_path_all(&auth_path, true).expect("compile local-auth");
    let refusal =
        contract::check_plan_target(&auth_plan, "web", map.as_ref(), &auth_path).unwrap_err();
    assert_eq!(refusal[0].span.line, 1);
    assert!(refusal[0].span.end_col > refusal[0].span.col);
    assert_eq!(
        refusal[0].file.as_deref(),
        Some(auth_path.canonicalize().unwrap().as_path())
    );
}

#[test]
fn dependency_graph_excludes_all_62_package_crates_from_contract_session_and_apps() {
    let manifest = contract::root::sdk_root().join("Cargo.toml");
    let out = Command::new("cargo")
        .args([
            "metadata",
            "--manifest-path",
            manifest.to_str().unwrap(),
            "--format-version",
            "1",
            "--offline",
        ])
        .output()
        .expect("cargo metadata");
    assert!(
        out.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let meta: Json = serde_json::from_slice(&out.stdout).unwrap();
    let packages = meta["packages"].as_array().unwrap();
    let mut id_to_name: HashMap<&str, &str> = HashMap::new();
    let mut name_to_id: HashMap<&str, &str> = HashMap::new();
    let mut checked_roots: Vec<String> = vec![
        "contract".into(),
        "exact-session".into(),
        "exact-static-web".into(),
    ];
    for p in packages {
        let id = p["id"].as_str().unwrap();
        let name = p["name"].as_str().unwrap();
        id_to_name.insert(id, name);
        name_to_id.insert(name, id);
        if p["manifest_path"].as_str().unwrap().contains("/apps/") {
            checked_roots.push(name.to_owned());
        }
    }
    let mut adj: HashMap<&str, Vec<&str>> = HashMap::new();
    for node in meta["resolve"]["nodes"].as_array().unwrap() {
        let id = node["id"].as_str().unwrap();
        let deps = node["deps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["pkg"].as_str().unwrap())
            .collect();
        adj.insert(id, deps);
    }

    checked_roots.sort();
    checked_roots.dedup();
    for root in &checked_roots {
        let root_id = name_to_id
            .get(root.as_str())
            .unwrap_or_else(|| panic!("expected workspace package `{root}` in cargo metadata"));
        let mut seen = HashSet::new();
        let mut stack = vec![*root_id];
        while let Some(cur) = stack.pop() {
            if !seen.insert(cur) {
                continue;
            }
            let dep_name = id_to_name[cur];
            assert!(
                !dep_name.starts_with("exact-pkg-") && dep_name != "exact-module-registry",
                "crate `{root}` must not transitively depend on `{dep_name}`"
            );
            if let Some(next) = adj.get(cur) {
                stack.extend(next.iter().copied());
            }
        }
    }
}

#[test]
fn optional_wire_result_cannot_be_bound_as_a_record_in_contract() {
    let app = App::new("optional-result");
    let root = App::new("optional-result-root");
    root.write("contract/cli/Cargo.toml", "");
    root.write(
        "modules/registry/declarations/optional-probe.json",
        r#"{"kind":"module-schema","schemaVersion":1,"name":"@exact/optional-probe","operations":[{"name":"getIcon","slice":"core","answers":"option<string>","result":{"kind":"option","inner":{"kind":"string","max_bytes":64}},"grants":[]}],"slices":{"core":{"linkUnit":"optional_probe_core","grants":[]}},"targetRefusals":{}}"#,
    );
    app.grant(&["@exact/optional-probe"], &[]);
    app.write(
        "valid.contract",
        r#"use getIcon from "@exact/optional-probe"
component App
  view
    text "icon"
"#,
    );
    assert!(diagnostics(
        &app.run_with_sdk_root(&root.0, &["valid.contract", "--json"]),
        0
    )
    .is_empty());
    app.write(
        "app.contract",
        r#"use getIcon from "@exact/optional-probe"

shape Icon
  value: option<string>

component App
  mutation icon as shape Icon
  action load
    send icon = getIcon()
  view
    text "icon"
"#,
    );
    let errors = diagnostics(
        &app.run_with_sdk_root(&root.0, &["app.contract", "--json"]),
        1,
    );
    assert!(
        errors.iter().any(|e| e["id"] == "contract-module-answers"
            && e["message"]
                .as_str()
                .unwrap()
                .contains("answers `option<string>`")),
        "{errors:?}"
    );
}

#[test]
fn legacy_substitute_values_do_not_hide_exports() {
    let app = App::new("legacy-substitute");
    app.write(
        "node_modules/legacy/package.json",
        r#"{"name":"legacy","exports":"./exact.json"}"#,
    );
    app.write("node_modules/legacy/exact.json", r#"{"kind":"interface","name":"legacy","names":[{"source":"get","answers":"string","substitute":{"schemaSlice":"core","default":"unadmitted"}}]}"#);
    app.write(
        "app.contract",
        r#"use get from "legacy"
component App
  resource value = get() as shape string
  view
    text value
"#,
    );
    app.grant(&["legacy"], &[]);
    assert!(diagnostics(
        &app.run(&[
            "app.contract",
            "--target",
            "web",
            "--json",
            "-o",
            "app.plan"
        ]),
        0
    )
    .is_empty());
    let plan = exact_plan::Plan::decode(&std::fs::read(app.0.join("app.plan")).unwrap()).unwrap();
    assert!(plan
        .modules
        .iter()
        .any(|row| plan.str(row.declared) == "get" && plan.str(row.package) == "legacy"));
    assert!(contract::reached_module_slices(&plan).is_empty());
}

#[cfg(unix)]
#[test]
fn clipboard_uses_the_checkout_pin_unless_a_workspace_explicitly_overrides_it() {
    let app = App::new("pin-authority");
    app.grant(
        &["@exact/clipboard"],
        &["clipboard.read", "clipboard.write"],
    );
    app.write("app.contract", CLIPBOARD_APP);
    let manifest = r#"{"name":"@exact/clipboard","exports":"./exact.json"}"#;
    let override_decl = r#"{"kind":"interface","name":"@exact/clipboard","names":[{"source":"workspaceOnly","answers":"string"}]}"#;
    let incidental = "node_modules/@exact/clipboard";
    app.write(&format!("{incidental}/package.json"), manifest);
    app.write(&format!("{incidental}/exact.json"), override_decl);

    let isolated = App::new("isolated-roots");
    isolated.write("checkout/contract/cli/Cargo.toml", "");
    let pin = std::fs::read_to_string(
        contract::root::sdk_root().join("modules/registry/declarations/clipboard.json"),
    )
    .unwrap();
    isolated.write(
        "checkout/modules/registry/declarations/clipboard.json",
        &pin,
    );
    let run = |input: &str| {
        app.run_with_sdk_root(
            &isolated.0.join("checkout"),
            &[input, "--json", "-o", "out.plan"],
        )
    };
    assert!(diagnostics(&run("app.contract"), 0).is_empty());
    let plan = exact_plan::Plan::decode(&std::fs::read(app.0.join("out.plan")).unwrap()).unwrap();
    assert_eq!(
        contract::reached_module_slices(&plan),
        vec![("@exact/clipboard".into(), "core".into())]
    );

    std::fs::remove_dir_all(app.0.join(incidental)).unwrap();
    let workspace_manifest = app.write("packages/clipboard/package.json", manifest);
    app.write("packages/clipboard/exact.json", override_decl);
    std::os::unix::fs::symlink(workspace_manifest.parent().unwrap(), app.0.join(incidental))
        .unwrap();
    app.write(
        "package.json",
        r#"{"dependencies":{"@exact/clipboard":"1.0.0"}}"#,
    );
    assert!(diagnostics(&run("app.contract"), 0).is_empty());
    app.write(
        "package.json",
        r#"{"workspaces":["packages/*"],"dependencies":{"@exact/clipboard":"workspace:*"}}"#,
    );
    app.write("nested/app.contract", CLIPBOARD_APP);
    app.write(
        "nested/app.json",
        &std::fs::read_to_string(app.0.join("app.json")).unwrap(),
    );
    app.write(
        "nested/package.json",
        r#"{"dependencies":{"@exact/clipboard":"1.0.0"}}"#,
    );
    assert!(diagnostics(&run("nested/app.contract"), 0).is_empty());
    assert_eq!(
        diagnostics(&run("app.contract"), 1)[0]["id"],
        "contract-use-unknown"
    );
    app.write("app.contract", "use workspaceOnly from \"@exact/clipboard\"\ncomponent App\n  view\n    text \"override\"\n");
    assert!(diagnostics(&run("app.contract"), 0).is_empty());
}

#[test]
fn invalid_schema_literals_report_the_bound_and_do_not_write_a_plan() {
    let app = App::new("literal-bounds");
    let sync = |interval: &str| {
        format!(
            r#"use registerSync from "@exact/background"
component App
  mutation enabled as shape bool
  action go
    send enabled = registerSync(taskId="x", minIntervalMs={interval})
  view
    text "x"
"#
        )
    };
    let remind = |id: &str, delimiter: char| {
        format!(
            r#"use scheduleLocal from "@exact/notifications"
component App
  action go
    scheduleLocal(id={delimiter}{id}{delimiter}, title="Tea")
  view
    text "x"
"#
        )
    };
    let declare = |source: &str| {
        if source.contains("@exact/background") {
            app.grant(&["@exact/background"], &["background.sync"]);
        } else {
            app.grant(&["@exact/notifications"], &["notifications.deliver"]);
        }
    };
    for (source, rule) in [
        (sync("15000.5"), "signed integer"),
        (sync("-1"), "at least 15000"),
        (remind(&"é".repeat(65), '"'), "128 UTF-8 bytes"),
        (remind(&"é".repeat(65), '`'), "128 UTF-8 bytes"),
    ] {
        declare(&source);
        app.write("app.contract", &source);
        let errors = diagnostics(
            &app.run(&[
                "app.contract",
                "--json",
                "--target",
                "ios",
                "-o",
                "out.plan",
            ]),
            1,
        );
        assert!(
            errors.iter().any(|e| e["id"] == "contract-module-bound"
                && e["message"].as_str().unwrap().contains(rule)),
            "{errors:?}"
        );
        assert!(!app.0.join("out.plan").exists());
    }
    for source in [
        sync("15000"),
        remind(&"é".repeat(64), '"'),
        remind(&"é".repeat(64), '`'),
    ] {
        declare(&source);
        app.write("app.contract", &source);
        assert!(
            diagnostics(&app.run(&["app.contract", "--json", "--target", "ios"]), 0).is_empty()
        );
    }
}

#[test]
fn a_targeted_watch_entry_checks_the_selected_plan_before_writing() {
    let app = App::new("watch-target");
    app.write(
        "app.json",
        r#"{"app":{"id":"example.watch","name":"Watch"},"host":{"ios":{}},"watch":{"source":"watch.contract","component":"App"},"packages":["@exact/local-auth"],"grants":["local-auth"],"apple":{"permissions":{"NSFaceIDUsageDescription":"Unlock on demand."}}}"#,
    );
    app.write("app.contract", "component App\n  view\n    text \"app\"\n");
    app.write(
        "watch.contract",
        include_str!("fixtures/standard_modules/local-auth.contract"),
    );
    let primary = diagnostics(&app.run(&["app.contract", "--target", "web", "--json"]), 1);
    assert!(contract::preflight(&app.0, None).is_ok());
    let errors = diagnostics(
        &app.run(&[
            "app.contract",
            "--entry",
            "watch",
            "--target",
            "web",
            "--json",
            "-o",
            "watch.plan",
        ]),
        1,
    );
    assert_eq!(errors, primary);
    assert_eq!(errors[0]["id"], "contract-module-target-unsupported");
    assert_eq!(errors[0]["pointer"], "/packages/0");
    assert!(errors[0]["file"].as_str().unwrap().ends_with("app.json"));
    assert!(errors[0]["message"]
        .as_str()
        .unwrap()
        .contains("@exact/local-auth"));
    assert!(!app.0.join("watch.plan").exists());
    assert!(diagnostics(
        &app.run(&[
            "app.contract",
            "--entry",
            "watch",
            "--target",
            "ios",
            "--json",
            "-o",
            "watch.plan",
        ]),
        0
    )
    .is_empty());
    let plan = exact_plan::Plan::decode(&std::fs::read(app.0.join("watch.plan")).unwrap()).unwrap();
    assert_eq!(
        contract::reached_module_slices(&plan)[0].0,
        "@exact/local-auth"
    );
}

#[test]
fn a_third_party_declaration_cannot_claim_a_first_party_identity() {
    let app = App::new("spoofed-identity");
    app.write(
        "node_modules/other/package.json",
        r#"{"name":"other","exports":"./exact.json"}"#,
    );
    app.write(
        "node_modules/other/exact.json",
        include_str!("../../../modules/registry/declarations/clipboard.json"),
    );
    app.write(
        "app.contract",
        &CLIPBOARD_APP.replace("@exact/clipboard", "other"),
    );
    let errors = diagnostics(&app.run(&["app.contract", "--json", "-o", "app.plan"]), 1);
    assert_eq!(errors[0]["id"], "contract-use-declaration");
    let message = errors[0]["message"].as_str().unwrap();
    assert!(
        message.contains("@exact/clipboard") && message.contains("other"),
        "{errors:?}"
    );
    assert!(!app.0.join("app.plan").exists());
}

#[test]
fn a_typescript_only_import_retains_the_pinned_package_rows() {
    let app = App::new("typescript-only-package");
    let source = app.write(
        "app.contract",
        "component App\n  view\n    text \"Clipboard\"\n",
    );
    let (without, _) = contract::compile_path_all(&source, false).unwrap();
    assert!(without.modules.is_empty());
    app.write(
        "app.ts",
        r#"import { readText } from "@exact/clipboard";
export const read = () => readText();
"#,
    );
    let (with, map) = contract::compile_path_all(&source, true).unwrap();
    let rows: Vec<_> = with
        .modules
        .iter()
        .map(|row| (with.str(row.package), with.str(row.declared)))
        .collect();
    assert_eq!(rows, [("@exact/clipboard", "readText")]);
    assert_eq!(
        contract::reached_module_slices(&with),
        vec![("@exact/clipboard".into(), "core".into())]
    );
    assert!(contract::check_plan_target(&with, "web", map.as_ref(), &source).is_ok());
}

/// A two-slice declaration whose `admin` slice alone is refused on `web`.
const SLICE_PROBE: &str = r#"{"kind":"module-schema","schemaVersion":1,"name":"@exact/slice-probe","operations":[{"name":"probe","slice":"core","answers":null,"grants":[]},{"name":"wipe","slice":"admin","answers":null,"grants":[]}],"slices":{"core":{"linkUnit":"probe_core","grants":[]},"admin":{"linkUnit":"probe_admin","grants":[],"targetRefusals":{"web":"no admin on the web"}}},"targetRefusals":{}}"#;

#[test]
fn a_slice_refused_on_a_target_refuses_only_plans_that_reach_it() {
    let app = App::new("slice-refusal");
    let root = App::new("slice-refusal-root");
    root.write("contract/cli/Cargo.toml", "");
    root.write(
        "modules/registry/declarations/slice-probe.json",
        SLICE_PROBE,
    );
    app.write(
        "app.json",
        r#"{"app":{"id":"example.slices","name":"Slices"},"packages":["@exact/slice-probe"]}"#,
    );
    let source = |names: &str, calls: &str| {
        format!("use {names} from \"@exact/slice-probe\"\n\ncomponent App\n  action go\n{calls}  view\n    button press=go testId=\"go\"\n      text \"Go\"\n")
    };
    let core_only = source("probe", "    probe()\n");
    let with_admin = source("probe, wipe", "    probe()\n    wipe()\n");
    let build = |text: &str, target: &str, code: i32| {
        app.write("app.contract", text);
        let _ = std::fs::remove_file(app.0.join("out.plan"));
        diagnostics(
            &app.run_with_sdk_root(
                &root.0,
                &[
                    "app.contract",
                    "--target",
                    target,
                    "--json",
                    "-o",
                    "out.plan",
                ],
            ),
            code,
        )
    };

    // A plan reaching only `core` is admitted on the web.
    assert!(build(&core_only, "web", 0).is_empty());
    let plan = exact_plan::Plan::decode(&std::fs::read(app.0.join("out.plan")).unwrap()).unwrap();
    assert_eq!(
        contract::reached_module_slices(&plan),
        vec![("@exact/slice-probe".into(), "core".into())]
    );

    // Reaching `admin` as well is refused on the web, naming the slice, once.
    let errors = build(&with_admin, "web", 1);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["id"], "contract-module-target-unsupported");
    let message = errors[0]["message"].as_str().unwrap();
    assert!(
        message.contains("slice `admin`") && message.contains("no admin on the web"),
        "{errors:?}"
    );
    assert!(!app.0.join("out.plan").exists());

    // The same plan is admitted where the slice is not refused.
    assert!(build(&with_admin, "ios", 0).is_empty());
}

#[test]
fn webview_partition_administration_is_refused_on_the_web() {
    let app = App::new("webview-partitions");
    app.write(
        "app.json",
        r#"{"app":{"id":"example.partitions","name":"Partitions"},"packages":["@exact/webview"],"grants":["webview.partition.attach","webview.partition.admin"]}"#,
    );
    let source = app.write(
        "app.contract",
        r#"use deletePartition from "@exact/webview"

component App
  action wipe
    deletePartition(partitionId="account-a")
  view
    button press=wipe testId="wipe"
      text "Wipe"
"#,
    );
    let (plan, map) = contract::compile_path_all(&source, true).expect("compile webview");
    assert_eq!(
        contract::reached_module_slices(&plan),
        vec![("@exact/webview".into(), "partitioned".into())]
    );
    let refusal = contract::check_plan_target(&plan, "web", map.as_ref(), &source).unwrap_err();
    assert_eq!(refusal.len(), 1);
    assert!(
        refusal[0].message.contains("slice `partitioned`")
            && refusal[0].message.contains("persistent storage partitions"),
        "{}",
        refusal[0].message
    );
    assert!(contract::check_plan_target(&plan, "ios", map.as_ref(), &source).is_ok());
    assert!(contract::check_plan_target(&plan, "android", map.as_ref(), &source).is_ok());
}
