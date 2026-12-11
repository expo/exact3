//! End-to-end CapSec Phase B integration & W1 seeded failure tests (`Ibex design record 0013` §3–4,
//! `Ibex design record 0013.000` §3.4–3.5).

use exact_grants::policy::{
    AppGrantPolicy, ApprovedDeployRecord, ModuleGraphInput, ResolvedPolicy,
};
use exact_grants::{GrantSet, HttpMethod, Operation, Origin};
use exact_js_ibex::capsec::{
    BudgetDebit, CapSecResolver, CapSecSession, DenialReason, DenialRecord, DenialSink,
};
use exact_js_ibex::capsec_carriers::{
    CarrierError, ExactFsCarrier, ExactHttpCarrier, FsBackend, HttpRequest, HttpResponse,
    HttpTransport, NativeModuleDispatcher,
};
use ibex_compile::{
    compile_with_resolver, CompileOptions, ModuleFormat, ModuleResolver, PackagePolicy,
    ResolveError, ResolveRequest, ResolvedModule,
};
use ibex_value::Value as JsValue;
use ibex_vm::{Vm, VmConfig};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const POLICY_JSON: &str = r#"{
    "version": 1,
    "app": [
        {
            "cap": "net.fetch",
            "target": { "kind": "origin", "origin": "https://api.example.com" },
            "methods": ["GET", "POST"]
        },
        {
            "cap": "net.fetch",
            "target": { "kind": "origin", "origin": "https://cdn.example.com" },
            "methods": ["GET"]
        },
        { "cap": "fs.read", "path": "/sandbox/data" },
        { "cap": "fs.write", "path": "/sandbox/data" },
        { "cap": "env.read", "name": "APP_MODE" },
        { "cap": "native.module", "module": "haptics", "ops": ["impact"] }
    ],
    "packages": {
        "sdk-a@1.0.0": {
            "allowImporters": ["app"],
            "grants": [
                {
                    "cap": "net.fetch",
                    "target": { "kind": "origin", "origin": "https://api.example.com" },
                    "methods": ["GET"]
                },
                { "cap": "env.read", "name": "APP_MODE" }
            ],
            "limits": {
                "net.fetch": { "maxCalls": 3, "maxResponseBytes": 64, "maxConcurrent": 1 }
            }
        },
        "sdk-b@1.0.0": {
            "allowImporters": ["app"],
            "grants": [
                {
                    "cap": "net.fetch",
                    "target": { "kind": "origin", "origin": "https://api.example.com" },
                    "methods": ["GET"]
                }
            ],
            "limits": {
                "net.fetch": { "maxCalls": 3, "maxResponseBytes": 64, "maxConcurrent": 2 }
            }
        }
    },
    "limits": {
        "net.fetch": { "maxCalls": 4, "maxResponseBytes": 128, "maxConcurrent": 2 }
    }
}"#;

fn build_resolved_policy() -> Arc<ResolvedPolicy> {
    resolve_test_policy(AppGrantPolicy::parse_json(POLICY_JSON).expect("valid policy"))
}

fn resolve_test_policy(policy: AppGrantPolicy) -> Arc<ResolvedPolicy> {
    let mut graph = ModuleGraphInput::default();
    graph
        .packages
        .insert("sdk-a@1.0.0".into(), "sha256-a".into());
    graph
        .packages
        .insert("sdk-b@1.0.0".into(), "sha256-b".into());
    graph.edges.insert(
        "app".into(),
        ["sdk-a@1.0.0".into(), "sdk-b@1.0.0".into()]
            .into_iter()
            .collect(),
    );
    Arc::new(policy.resolve(&graph).expect("resolves cleanly"))
}

struct MapResolver {
    files: HashMap<String, (String, String)>,
}

impl ModuleResolver for MapResolver {
    fn resolve(&mut self, req: ResolveRequest<'_>) -> Result<ResolvedModule, ResolveError> {
        let key = req.specifier;
        if key.starts_with("exact:") {
            return Ok(ResolvedModule {
                id: key.to_string(),
                source: String::new(),
                format: ModuleFormat::VirtualCap,
                side_effects: false,
                package_id: String::new(),
                inject_globals: Vec::new(),
            });
        }
        let Some((pkg, src)) = self.files.get(key) else {
            return Err(ResolveError::new(format!("missing {key}")));
        };
        Ok(ResolvedModule {
            id: key.to_string(),
            source: src.clone(),
            format: ModuleFormat::Esm,
            side_effects: true,
            package_id: pkg.clone(),
            inject_globals: Vec::new(),
        })
    }
}

fn compile_capsec_bundle(policy: &ResolvedPolicy) -> Vec<u8> {
    let mut allowed_imports = HashMap::new();
    for (imp, targets) in policy.allowed_imports() {
        allowed_imports.insert(imp.clone(), targets.iter().cloned().collect::<HashSet<_>>());
    }
    let mut allowed_capabilities = HashMap::new();
    allowed_capabilities.insert(
        "app".to_string(),
        policy
            .policy()
            .app
            .capability_specifiers()
            .into_iter()
            .collect::<HashSet<_>>(),
    );
    for (pkg, cfg) in &policy.policy().packages {
        allowed_capabilities.insert(
            pkg.clone(),
            cfg.grants
                .capability_specifiers()
                .into_iter()
                .collect::<HashSet<_>>(),
        );
    }

    let mut files = HashMap::new();
    files.insert(
        "app.js".into(),
        (
            "app".into(),
            r#"
            import { get as envGet } from "exact:env";
            import { invoke as hapticsInvoke } from "exact:mod/haptics";
            import { readSdkMode } from "sdk-a";
            export function readAppMode() { return envGet("APP_MODE"); }
            export { readSdkMode };
            export function runImpact() { return hapticsInvoke("impact", "light"); }
            export function runForbiddenOp() { return hapticsInvoke("vibrate", "hard"); }
            export function checkDeniedApp() {
                try { envGet("APP_MODE"); return "unexpected-ok"; }
                catch (e) { return `${e.code}:${e.reason}:${Object.isFrozen(e)}`; }
            }
            export function checkDeniedSdk() {
                try { readSdkMode(); return "unexpected-ok"; }
                catch (e) { return `${e.code}:${e.reason}:${Object.isFrozen(e)}`; }
            }
            "#
            .into(),
        ),
    );
    files.insert(
        "sdk-a".into(),
        (
            "sdk-a@1.0.0".into(),
            r#"
            import { get as envGet } from "exact:env";
            export function readSdkMode() { return envGet("APP_MODE"); }
            "#
            .into(),
        ),
    );

    let mut resolver = MapResolver { files };
    let opts = CompileOptions {
        is_typescript: false,
        filename: "app.js".into(),
        return_module_namespace: true,
        package_policy: Some(PackagePolicy {
            allowed_imports,
            allowed_capabilities,
            default_deny_imports: true,
            default_deny_capabilities: true,
            freeze_cjs_exports: true,
        }),
        ..CompileOptions::default()
    };
    compile_with_resolver("app.js", &mut resolver, &opts).expect("compiles with PackagePolicy")
}

#[test]
fn engine_calls_honor_the_configured_policy_on_each_fresh_evaluation() {
    use exact_js_api::{BytecodeFormat, CompiledModule, EngineConfig, JsEngine};
    use exact_js_ibex::IbexEngine;
    use exact_plan::Value;

    let policy = build_resolved_policy();
    let bytes = compile_capsec_bundle(&policy);
    let approval = ApprovedDeployRecord::from_artifacts(&bytes, &policy);
    let session = CapSecSession::new(policy).with_approval_record(approval);
    let resolver = CapSecResolver::new(session.clone())
        .with_env(BTreeMap::from([("APP_MODE".into(), "test".into())]))
        .with_native_modules(Arc::new(MockHaptics));
    let mut engine = IbexEngine::new(EngineConfig::default()).unwrap();
    engine.set_capability_resolver(resolver);
    let module = CompiledModule {
        name: "app".into(),
        format: BytecodeFormat::Ibex,
        bytes,
    };
    let first = engine
        .call_stateless(&module, "readAppMode", &[], None)
        .unwrap();
    assert_eq!(
        Value::from_bytes(&first.value_bytes).unwrap().as_str(),
        Some("test")
    );

    session.set_session_grant(GrantSet::none()).unwrap();
    let denied = engine
        .call_stateless(&module, "checkDeniedApp", &[], None)
        .unwrap();
    assert_eq!(
        Value::from_bytes(&denied.value_bytes).unwrap().as_str(),
        Some("CAP_DENIED:outside_grant:true")
    );
    assert_eq!(engine.template_captures(), 0);
}

struct MockHaptics;

impl NativeModuleDispatcher for MockHaptics {
    fn invoke(
        &self,
        module: &str,
        op: &str,
        payload: &str,
    ) -> Result<Box<dyn std::io::Read>, String> {
        Ok(Box::new(std::io::Cursor::new(format!(
            "{module}:{op}:{payload}"
        ))))
    }
}

#[test]
fn three_gate_lifecycle_live_env_narrowing_and_coordinated_revocation() {
    let policy = build_resolved_policy();
    let ibc = compile_capsec_bundle(&policy);
    let approval = ApprovedDeployRecord::from_artifacts(&ibc, &policy);

    // Seeded Gate 1 refusal: tampered .ibc bytes fail BEFORE any bytecode executes.
    {
        let mut bad_ibc = ibc.clone();
        let last = bad_ibc.len() - 1;
        bad_ibc[last] ^= 0xff;
        let session = CapSecSession::new(policy.clone()).with_approval_record(approval.clone());
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.set_cap_resolver(Box::new(CapSecResolver::new(session)));
        assert!(
            vm.load_module_id(bad_ibc).is_err(),
            "tampered .ibc must fail Gate 1 approval check"
        );
    }

    // Seeded Gate 1 refusal: multi-package bundle without frozen globalThis fails closed.
    {
        let session = CapSecSession::new(policy.clone()).with_approval_record(approval.clone());
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.set_cap_resolver(Box::new(CapSecResolver::new(session)));
        assert!(
            vm.load_module_id(ibc.clone()).is_err(),
            "multi-package bundle without frozen globalThis must fail closed"
        );
    }

    // Gate 1 loads even when session_grant is ALREADY narrowed to empty `{}` (zero-recompile).
    let session = CapSecSession::new(policy.clone()).with_approval_record(approval);
    session.set_session_grant(GrantSet::none()).unwrap();

    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.lockdown_intrinsics_with_options(true);
    vm.set_cap_resolver(Box::new(
        CapSecResolver::new(session.clone())
            .with_env(BTreeMap::from([("APP_MODE".into(), "production".into())]))
            .with_native_modules(Arc::new(MockHaptics)),
    ));
    let ns = vm
        .run_module(ibc)
        .expect("Gate 1 + Gate 2 bind cleanly even while session is narrowed");
    let ns_root = vm.push_root(ns);

    let export_fn = |vm: &mut Vm, name: &str| {
        let atom = vm.roots.atoms.intern(name);
        let ns_live = vm.root_at(ns_root);
        ibex_vm::object::get_prop_result(vm, ns_live, atom, None).unwrap()
    };

    // Gate 3: while narrowed to empty `{}`, already-bound closures fail with frozen CAP_DENIED!
    let check_app = export_fn(&mut vm, "checkDeniedApp");
    let check_app_root = vm.push_root(check_app);
    let check_sdk = export_fn(&mut vm, "checkDeniedSdk");
    let check_sdk_root = vm.push_root(check_sdk);
    let app_res = vm
        .call_value(vm.root_at(check_app_root), JsValue::UNDEFINED, &[])
        .unwrap();
    let app_str =
        unsafe { ibex_vm::string::heap_string_to_rust(&vm.heap, app_res.as_ptr().unwrap()) };
    let sdk_res = vm
        .call_value(vm.root_at(check_sdk_root), JsValue::UNDEFINED, &[])
        .unwrap();
    let sdk_str =
        unsafe { ibex_vm::string::heap_string_to_rust(&vm.heap, sdk_res.as_ptr().unwrap()) };
    assert_eq!(app_str, "CAP_DENIED:outside_grant:true");
    assert_eq!(sdk_str, "CAP_DENIED:outside_grant:true");

    // Restore session grant to full app ceiling -> ALREADY-BOUND closures now succeed with ZERO recompile!
    session
        .set_session_grant(policy.policy().app.clone())
        .unwrap();
    let read_app = export_fn(&mut vm, "readAppMode");
    let read_app_root = vm.push_root(read_app);
    let read_sdk = export_fn(&mut vm, "readSdkMode");
    let read_sdk_root = vm.push_root(read_sdk);
    let run_impact = export_fn(&mut vm, "runImpact");
    let run_impact_root = vm.push_root(run_impact);
    let run_forbid = export_fn(&mut vm, "runForbiddenOp");
    let run_forbid_root = vm.push_root(run_forbid);

    let v_app = vm
        .call_value(vm.root_at(read_app_root), JsValue::UNDEFINED, &[])
        .unwrap();
    let v_app_str =
        unsafe { ibex_vm::string::heap_string_to_rust(&vm.heap, v_app.as_ptr().unwrap()) };
    let v_sdk = vm
        .call_value(vm.root_at(read_sdk_root), JsValue::UNDEFINED, &[])
        .unwrap();
    let v_sdk_str =
        unsafe { ibex_vm::string::heap_string_to_rust(&vm.heap, v_sdk.as_ptr().unwrap()) };
    let v_imp = vm
        .call_value(vm.root_at(run_impact_root), JsValue::UNDEFINED, &[])
        .unwrap();
    let v_imp_str =
        unsafe { ibex_vm::string::heap_string_to_rust(&vm.heap, v_imp.as_ptr().unwrap()) };
    assert_eq!(v_app_str, "production");
    assert_eq!(v_sdk_str, "production");
    assert_eq!(v_imp_str, "haptics:impact:light");
    // Disallowed native module op ("vibrate") fails closed at Gate 3!
    assert!(vm
        .call_value(vm.root_at(run_forbid_root), JsValue::UNDEFINED, &[])
        .is_err());

    // Coordinated revocation advances LiveSessionState + Vm::revoke_all_caps + transport teardown!
    let torn_down = Arc::new(AtomicBool::new(false));
    let td_clone = torn_down.clone();
    let report = session.revoke_all(&mut vm, move || {
        td_clone.store(true, Ordering::SeqCst);
    });
    assert!(torn_down.load(Ordering::SeqCst));
    assert!(report.session_epoch >= 2);
    // Previously minted HostCap closures now fail at the VM CapTable epoch check!
    assert!(vm
        .call_value(vm.root_at(read_app_root), JsValue::UNDEFINED, &[])
        .is_err());
    // Direct carrier authorization also refuses with Revoked!
    let rev_err = session
        .authorize_op(
            "app",
            &Operation::EnvRead {
                name: "APP_MODE".into(),
            },
            BudgetDebit::one_call(),
        )
        .err()
        .expect("revoked session refuses");
    assert_eq!(rev_err.reason, DenialReason::Revoked);
}

#[test]
fn hierarchical_budgets_and_session_epoch_leases_across_turn_and_session_resets() {
    let policy = build_resolved_policy();
    let session = CapSecSession::new(policy);
    let op = Operation::FetchMethod {
        origin: Origin::new("https", "api.example.com", 443),
        method: HttpMethod::Get,
    };

    // App maxCalls = 4; sdk-a maxCalls = 3; sdk-b maxCalls = 3.
    // 2 calls from sdk-a + 2 calls from sdk-b hit the shared app ceiling of 4.
    for _ in 0..2 {
        drop(
            session
                .authorize_op("sdk-a@1.0.0", &op, BudgetDebit::one_call())
                .unwrap(),
        );
    }
    for _ in 0..2 {
        drop(
            session
                .authorize_op("sdk-b@1.0.0", &op, BudgetDebit::one_call())
                .unwrap(),
        );
    }
    let exhausted = session
        .authorize_op("sdk-b@1.0.0", &op, BudgetDebit::one_call())
        .err()
        .expect("5th aggregate call must hit parent app maxCalls=4");
    assert_eq!(exhausted.reason, DenialReason::BudgetExhausted);

    // Hold an in-flight lease on sdk-a (maxConcurrent=1) across reset_turn().
    session.reset_turn();
    let held_lease = session
        .authorize_op("sdk-a@1.0.0", &op, BudgetDebit::one_call())
        .unwrap();
    assert_eq!(session.in_flight_count("sdk-a@1.0.0", "net.fetch"), 1);

    // reset_turn() resets calls, but MUST preserve active in_flight concurrency counts!
    session.reset_turn();
    assert_eq!(session.in_flight_count("sdk-a@1.0.0", "net.fetch"), 1);
    let blocked_conc = session
        .authorize_op("sdk-a@1.0.0", &op, BudgetDebit::one_call())
        .err()
        .expect("active in_flight lease must still block maxConcurrent=1 after reset_turn");
    assert_eq!(blocked_conc.reason, DenialReason::BudgetExhausted);

    // reset_session() bumps session_epoch and clears in_flight.
    let new_epoch = session.reset_session();
    assert!(new_epoch > held_lease.session_epoch());
    let new_lease = session
        .authorize_op("sdk-a@1.0.0", &op, BudgetDebit::one_call())
        .unwrap();
    assert_eq!(session.in_flight_count("sdk-a@1.0.0", "net.fetch"), 1);

    // Dropping the STALE lease from epoch 1 must be a no-op and NOT decrement epoch 2's in_flight!
    drop(held_lease);
    assert_eq!(session.in_flight_count("sdk-a@1.0.0", "net.fetch"), 1);
    drop(new_lease);
    assert_eq!(session.in_flight_count("sdk-a@1.0.0", "net.fetch"), 0);
}

#[test]
fn seeded_reentrant_denial_sink_never_deadlocks_and_third_party_denials_never_suggest_grants() {
    let policy = build_resolved_policy();
    let captured: Arc<Mutex<Vec<DenialRecord>>> = Arc::new(Mutex::new(Vec::new()));

    struct ReentrantSink {
        captured: Arc<Mutex<Vec<DenialRecord>>>,
        session_slot: Arc<Mutex<Option<CapSecSession>>>,
    }
    impl DenialSink for ReentrantSink {
        fn on_denial(&self, record: &DenialRecord) {
            self.captured.lock().unwrap().push(record.clone());
            // Re-enter `CapSecSession` lock inside `on_denial`: deadlocks immediately if
            // `authorize_op` failed to drop `Mutex<LiveSessionState>` before calling sink!
            if let Some(sess) = self.session_slot.lock().unwrap().as_ref() {
                let _ = sess.session_epoch();
                let _ = sess.turn_id();
            }
        }
    }

    let session_slot = Arc::new(Mutex::new(None));
    let sink = Arc::new(ReentrantSink {
        captured: captured.clone(),
        session_slot: session_slot.clone(),
    });
    let session = CapSecSession::new(policy).with_denial_sink(sink);
    *session_slot.lock().unwrap() = Some(session.clone());

    // Third-party package denied for DELETE on api.example.com (MethodDenied, NO suggested grant!).
    let del_op = Operation::FetchMethod {
        origin: Origin::new("https", "api.example.com", 443),
        method: HttpMethod::Delete,
    };
    let pkg_denial = session
        .authorize_op("sdk-a@1.0.0", &del_op, BudgetDebit::one_call())
        .err()
        .unwrap();
    assert_eq!(pkg_denial.reason, DenialReason::MethodDenied);
    assert!(pkg_denial.untrusted);
    assert_eq!(pkg_denial.suggested_minimal_grant, None);

    // App principal denied for evil.example.com gets untrusted=true + sanitized minimal hint.
    let app_op = Operation::FetchMethod {
        origin: Origin::new("https", "evil.example.com", 443),
        method: HttpMethod::Get,
    };
    let app_denial = session
        .authorize_op("app", &app_op, BudgetDebit::one_call())
        .err()
        .unwrap();
    assert_eq!(app_denial.reason, DenialReason::OutsideGrant);
    assert!(app_denial.untrusted);
    assert!(app_denial.suggested_minimal_grant.is_some());
    assert_eq!(captured.lock().unwrap().len(), 2);
}

struct MockTransport {
    dns: BTreeMap<String, Vec<IpAddr>>,
    seen_requests: Mutex<Vec<HttpRequest>>,
    hops_sent: AtomicUsize,
    responder: Box<dyn Fn(&HttpRequest) -> HttpResponse + Send + Sync>,
}

impl HttpTransport for MockTransport {
    fn resolve_ips(&self, host: &str) -> Result<Vec<IpAddr>, String> {
        self.dns
            .get(host)
            .cloned()
            .ok_or_else(|| format!("NXDOMAIN {host}"))
    }

    fn send_hop(
        &self,
        req: &HttpRequest,
        _resolved_ip: IpAddr,
    ) -> Result<HttpResponse<Box<dyn std::io::Read>>, String> {
        self.hops_sent.fetch_add(1, Ordering::SeqCst);
        self.seen_requests.lock().unwrap().push(req.clone());
        let response = (self.responder)(req);
        Ok(HttpResponse {
            status: response.status,
            headers: response.headers,
            body: Box::new(std::io::Cursor::new(response.body)),
        })
    }
}

#[test]
fn seeded_http_carrier_enforces_redirects_header_stripping_ssrf_and_size_caps() {
    let policy = build_resolved_policy();

    // 1. Cross-origin redirect strips Authorization/Cookie/Proxy-Authorization while keeping X-Trace.
    {
        let session = CapSecSession::new(policy.clone());
        let transport = Arc::new(MockTransport {
            dns: BTreeMap::from([
                (
                    "api.example.com".into(),
                    vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))],
                ),
                (
                    "cdn.example.com".into(),
                    vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 35))],
                ),
            ]),
            seen_requests: Mutex::new(Vec::new()),
            hops_sent: AtomicUsize::new(0),
            responder: Box::new(|req| {
                if req.origin.host == "api.example.com" {
                    HttpResponse {
                        status: 302,
                        headers: vec![("Location".into(), "https://cdn.example.com/asset".into())],
                        body: Vec::new(),
                    }
                } else {
                    HttpResponse {
                        status: 200,
                        headers: Vec::new(),
                        body: b"ok".to_vec(),
                    }
                }
            }),
        });
        let carrier = ExactHttpCarrier::new(session, transport.clone());
        let resp = carrier
            .fetch(
                "app",
                "https://api.example.com/start",
                "POST",
                vec![
                    ("Authorization".into(), "Bearer secret".into()),
                    ("Cookie".into(), "sid=abc".into()),
                    ("Proxy-Authorization".into(), "Basic xyz".into()),
                    ("X-Trace".into(), "keep-me".into()),
                ],
                b"payload".to_vec(),
                4096,
            )
            .expect("allowed redirect succeeds");
        assert_eq!(resp.body, b"ok");
        let seen = transport.seen_requests.lock().unwrap();
        assert_eq!(seen.len(), 2);
        // 302 on POST converts to GET and strips all cross-origin credentials!
        assert_eq!(seen[1].method, HttpMethod::Get);
        assert!(seen[1].body.is_empty());
        assert_eq!(seen[1].headers, vec![("X-Trace".into(), "keep-me".into())]);
    }

    // 2. Seeded refusal: redirect to disallowed origin fails Gate 3 on hop 2!
    {
        let session = CapSecSession::new(policy.clone());
        let transport = Arc::new(MockTransport {
            dns: BTreeMap::from([
                (
                    "api.example.com".into(),
                    vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))],
                ),
                (
                    "evil.example.com".into(),
                    vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 99))],
                ),
            ]),
            seen_requests: Mutex::new(Vec::new()),
            hops_sent: AtomicUsize::new(0),
            responder: Box::new(|_| HttpResponse {
                status: 302,
                headers: vec![("Location".into(), "https://evil.example.com/steal".into())],
                body: Vec::new(),
            }),
        });
        let carrier = ExactHttpCarrier::new(session, transport.clone());
        let err = carrier
            .fetch(
                "app",
                "https://api.example.com/start",
                "GET",
                Vec::new(),
                Vec::new(),
                4096,
            )
            .unwrap_err();
        assert!(matches!(err, CarrierError::Denied(d) if d.reason == DenialReason::OutsideGrant));
        assert_eq!(transport.hops_sent.load(Ordering::SeqCst), 1);
    }

    // 3. Seeded refusal: DNS rebinding to cloud metadata (IPv4 + IPv6) or RFC1918 blocked BEFORE send_hop!
    for bad_ip in [
        IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
        IpAddr::V6(Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254)),
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
    ] {
        let session = CapSecSession::new(policy.clone());
        let transport = Arc::new(MockTransport {
            dns: BTreeMap::from([("api.example.com".into(), vec![bad_ip])]),
            seen_requests: Mutex::new(Vec::new()),
            hops_sent: AtomicUsize::new(0),
            responder: Box::new(|_| panic!("send_hop must NEVER run on blocked resolved IP")),
        });
        let carrier = ExactHttpCarrier::new(session, transport.clone());
        let err = carrier
            .fetch(
                "app",
                "https://api.example.com/data",
                "GET",
                Vec::new(),
                Vec::new(),
                4096,
            )
            .unwrap_err();
        assert!(
            matches!(err, CarrierError::Denied(_)),
            "expected denial for {bad_ip}"
        );
        assert_eq!(transport.hops_sent.load(Ordering::SeqCst), 0);
    }

    // The resolved address must admit the same method as the requested origin.
    {
        let mut policy = policy.policy().clone();
        policy.app = policy.app.with(exact_grants::Grant::FetchMethods {
            target: exact_grants::FetchTarget::LocalNetwork { loopback: false },
            methods: [HttpMethod::Get].into_iter().collect(),
        });
        let session = CapSecSession::new(resolve_test_policy(policy));
        let transport = Arc::new(MockTransport {
            dns: BTreeMap::from([(
                "api.example.com".into(),
                vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))],
            )]),
            seen_requests: Mutex::new(Vec::new()),
            hops_sent: AtomicUsize::new(0),
            responder: Box::new(|_| HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: Vec::new(),
            }),
        });
        let carrier = ExactHttpCarrier::new(session, transport.clone());
        for method in ["GET", "POST"] {
            let result = carrier.fetch(
                "app",
                "https://api.example.com/",
                method,
                Vec::new(),
                Vec::new(),
                4096,
            );
            assert_eq!(result.is_ok(), method == "GET");
        }
        assert_eq!(transport.hops_sent.load(Ordering::SeqCst), 1);
    }

    // 4. Seeded refusal: response exceeding maxResponseBytes (64 for sdk-a) or VM heap headroom rejected!
    {
        let session = CapSecSession::new(policy);
        let transport = Arc::new(MockTransport {
            dns: BTreeMap::from([(
                "api.example.com".into(),
                vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))],
            )]),
            seen_requests: Mutex::new(Vec::new()),
            hops_sent: AtomicUsize::new(0),
            responder: Box::new(|_| HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: vec![b'x'; 80],
            }),
        });
        let carrier = ExactHttpCarrier::new(session, transport);
        let err = carrier
            .fetch(
                "sdk-a@1.0.0",
                "https://api.example.com/big",
                "GET",
                Vec::new(),
                Vec::new(),
                4096,
            )
            .unwrap_err();
        assert!(
            matches!(err, CarrierError::Denied(d) if d.reason == DenialReason::BudgetExhausted)
        );

        let heap_err = carrier
            .fetch(
                "app",
                "https://api.example.com/big",
                "GET",
                Vec::new(),
                Vec::new(),
                32,
            )
            .unwrap_err();
        assert!(matches!(heap_err, CarrierError::HeapBudgetExceeded(_)));
    }
}

struct MockFs {
    symlinks: BTreeMap<String, String>,
    files: Mutex<BTreeMap<String, String>>,
    reads: AtomicUsize,
}

impl FsBackend for MockFs {
    fn realize_path(&self, spelt_path: &str) -> Result<String, String> {
        Ok(self
            .symlinks
            .get(spelt_path)
            .cloned()
            .unwrap_or_else(|| spelt_path.to_string()))
    }

    fn open_read(&self, realized_path: &str) -> Result<Box<dyn std::io::Read>, String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.files
            .lock()
            .unwrap()
            .get(realized_path)
            .cloned()
            .map(|s| Box::new(std::io::Cursor::new(s)) as Box<dyn std::io::Read>)
            .ok_or_else(|| "not found".into())
    }

    fn write_string(&self, realized_path: &str, text: &str) -> Result<(), String> {
        self.files
            .lock()
            .unwrap()
            .insert(realized_path.to_string(), text.to_string());
        Ok(())
    }
}

#[test]
fn seeded_fs_carrier_blocks_symlink_escape_outside_granted_root() {
    let policy = build_resolved_policy();
    let session = CapSecSession::new(policy);
    let backend = Arc::new(MockFs {
        symlinks: BTreeMap::from([("/sandbox/data/link.txt".into(), "/etc/passwd".into())]),
        files: Mutex::new(BTreeMap::from([
            ("/sandbox/data/ok.txt".into(), "hello".into()),
            ("/etc/passwd".into(), "root:x:0:0".into()),
        ])),
        reads: AtomicUsize::new(0),
    });
    let fs = ExactFsCarrier::new(session, backend.clone());

    assert_eq!(
        fs.read_text("app", "/sandbox/data/ok.txt", 4096).unwrap(),
        "hello"
    );
    assert_eq!(backend.reads.load(Ordering::SeqCst), 1);

    // Seeded refusal: spelt path is inside `/sandbox/data`, but symlink realizes to `/etc/passwd`!
    let err = fs
        .read_text("app", "/sandbox/data/link.txt", 4096)
        .unwrap_err();
    assert!(matches!(err, CarrierError::Denied(d) if d.reason == DenialReason::OutsideGrant));
    assert_eq!(
        backend.reads.load(Ordering::SeqCst),
        1,
        "must never read escaped symlink"
    );
}

#[test]
fn file_and_native_payloads_obey_directional_limits() {
    use exact_grants::policy::CarrierBudgetSpec;
    use exact_js_ibex::capsec_carriers::ExactNativeModuleCarrier;
    let mut policy = build_resolved_policy().policy().clone();
    for (family, spec) in [
        (
            "fs.read",
            CarrierBudgetSpec {
                max_response_bytes: Some(3),
                ..Default::default()
            },
        ),
        (
            "fs.write",
            CarrierBudgetSpec {
                max_request_bytes: Some(3),
                max_bytes_out: Some(3),
                ..Default::default()
            },
        ),
        (
            "native.module",
            CarrierBudgetSpec {
                max_request_bytes: Some(4),
                max_bytes_out: Some(4),
                max_response_bytes: Some(1),
                ..Default::default()
            },
        ),
    ] {
        policy.limits.insert(family.into(), spec);
    }
    let session = CapSecSession::new(resolve_test_policy(policy));
    let path = "/sandbox/data/ok.txt";
    let backend = Arc::new(MockFs {
        symlinks: BTreeMap::new(),
        files: Mutex::new(BTreeMap::from([(path.into(), "abcd".into())])),
        reads: AtomicUsize::new(0),
    });
    let fs = ExactFsCarrier::new(session.clone(), backend.clone());
    let budget_denied =
        |e| matches!(e, CarrierError::Denied(d) if d.reason == DenialReason::BudgetExhausted);
    assert!(budget_denied(fs.read_text("app", path, 4096).unwrap_err()));
    assert!(budget_denied(
        fs.write_text("app", path, "xxxx").unwrap_err()
    ));
    assert_eq!(backend.files.lock().unwrap()[path], "abcd");
    fs.write_text("app", path, "abc").unwrap();
    assert_eq!(fs.read_text("app", path, 4096).unwrap(), "abc");
    let native = ExactNativeModuleCarrier::new(session, Arc::new(MockHaptics));
    assert!(budget_denied(
        native
            .invoke("app", "haptics", "impact", "xxxxx", 4096)
            .unwrap_err()
    ));
    assert!(budget_denied(
        native
            .invoke("app", "haptics", "impact", "x", 4096)
            .unwrap_err()
    ));
}

#[test]
fn expired_lease_refuses_native_read_and_eof_without_charging_replacement() {
    use exact_grants::policy::CarrierBudgetSpec;
    use exact_js_ibex::capsec_carriers::ExactNativeModuleCarrier;
    use std::io::{Cursor, Read, Result as IoResult};

    struct ResetReader {
        session: Option<CapSecSession>,
        bytes: Cursor<Vec<u8>>,
    }
    impl Read for ResetReader {
        fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
            if let Some(session) = self.session.take() {
                session.reset_session();
            }
            self.bytes.read(buf)
        }
    }
    struct Dispatcher {
        session: CapSecSession,
    }
    impl NativeModuleDispatcher for Dispatcher {
        fn invoke(&self, _: &str, _: &str, payload: &str) -> Result<Box<dyn Read>, String> {
            Ok(Box::new(ResetReader {
                session: (payload != "fresh").then(|| self.session.clone()),
                bytes: Cursor::new(if payload == "empty" {
                    Vec::new()
                } else {
                    vec![b'x']
                }),
            }))
        }
    }
    let mut policy = build_resolved_policy().policy().clone();
    policy.limits.insert(
        "native.module".into(),
        CarrierBudgetSpec {
            max_response_bytes: Some(1),
            ..Default::default()
        },
    );
    let session = CapSecSession::new(resolve_test_policy(policy));
    let carrier = ExactNativeModuleCarrier::new(session.clone(), Arc::new(Dispatcher { session }));
    for stale in ["empty", "body"] {
        assert!(
            matches!(carrier.invoke("app","haptics","impact",stale,4096), Err(CarrierError::Denied(d)) if d.reason == DenialReason::Revoked)
        );
        assert_eq!(
            carrier
                .invoke("app", "haptics", "impact", "fresh", 4096)
                .unwrap(),
            "x"
        );
    }
}

#[test]
fn seeded_http_carrier_blocks_non_global_ips_handles_protocol_relative_redirects_and_at_paths() {
    let policy = build_resolved_policy();

    // 1. Non-global resolved IPs (unspecified, CGNAT, cloud CGNAT metadata, IPv4-compatible IPv6,
    // multicast, broadcast, documentation/reserved) are denied under a normal domain grant.
    let non_global_ips = [
        IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        IpAddr::V4(Ipv4Addr::new(0, 1, 2, 3)),
        IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(100, 100, 100, 200)),
        IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0, 0x7f00, 0x0001)),
        IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0x6464, 0x64c8)),
        IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1)),
        IpAddr::V4(Ipv4Addr::BROADCAST),
        IpAddr::V4(Ipv4Addr::new(240, 0, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)),
        IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1)),
        IpAddr::V6(Ipv6Addr::new(0x2001, 0x0db8, 0, 0, 0, 0, 0, 1)),
        IpAddr::V6(Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 1)),
    ];
    for bad_ip in non_global_ips {
        let session = CapSecSession::new(policy.clone());
        let transport = Arc::new(MockTransport {
            dns: BTreeMap::from([("api.example.com".into(), vec![bad_ip])]),
            seen_requests: Mutex::new(Vec::new()),
            hops_sent: AtomicUsize::new(0),
            responder: Box::new(|_| panic!("send_hop must not run on non-global resolved IP")),
        });
        let carrier = ExactHttpCarrier::new(session, transport.clone());
        let err = carrier
            .fetch(
                "app",
                "https://api.example.com/data",
                "GET",
                Vec::new(),
                Vec::new(),
                4096,
            )
            .unwrap_err();
        assert!(
            matches!(err, CarrierError::Denied(ref d) if d.reason == DenialReason::OutsideGrant),
            "expected OutsideGrant denial for {bad_ip}, got {err:?}"
        );
        assert_eq!(transport.hops_sent.load(Ordering::SeqCst), 0);
    }

    // 2. Protocol-relative redirect `Location: //cdn.example.com/asset` resolves cross-origin
    // and strips `Authorization`, while `//evil.example/steal` is refused by Gate 3.
    {
        let session = CapSecSession::new(policy.clone());
        let transport = Arc::new(MockTransport {
            dns: BTreeMap::from([
                (
                    "api.example.com".into(),
                    vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))],
                ),
                (
                    "cdn.example.com".into(),
                    vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 35))],
                ),
            ]),
            seen_requests: Mutex::new(Vec::new()),
            hops_sent: AtomicUsize::new(0),
            responder: Box::new(|req| {
                if req.origin.host == "api.example.com" {
                    HttpResponse {
                        status: 302,
                        headers: vec![("Location".into(), "//cdn.example.com/asset".into())],
                        body: Vec::new(),
                    }
                } else {
                    HttpResponse {
                        status: 200,
                        headers: Vec::new(),
                        body: b"cdn".to_vec(),
                    }
                }
            }),
        });
        let carrier = ExactHttpCarrier::new(session, transport.clone());
        let resp = carrier
            .fetch(
                "app",
                "https://api.example.com/start",
                "GET",
                vec![
                    ("Authorization".into(), "Bearer secret".into()),
                    ("X-Trace".into(), "ok".into()),
                ],
                Vec::new(),
                4096,
            )
            .expect("allowed protocol-relative redirect succeeds");
        assert_eq!(resp.body, b"cdn");
        let seen = transport.seen_requests.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].url, "https://cdn.example.com/asset");
        assert_eq!(seen[1].origin.host, "cdn.example.com");
        assert_eq!(seen[1].headers, vec![("X-Trace".into(), "ok".into())]);
    }
    {
        let session = CapSecSession::new(policy.clone());
        let transport = Arc::new(MockTransport {
            dns: BTreeMap::from([(
                "api.example.com".into(),
                vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))],
            )]),
            seen_requests: Mutex::new(Vec::new()),
            hops_sent: AtomicUsize::new(0),
            responder: Box::new(|_| HttpResponse {
                status: 302,
                headers: vec![("Location".into(), "//evil.example/steal".into())],
                body: Vec::new(),
            }),
        });
        let carrier = ExactHttpCarrier::new(session, transport.clone());
        let err = carrier
            .fetch(
                "app",
                "https://api.example.com/start",
                "GET",
                vec![("Authorization".into(), "Bearer secret".into())],
                Vec::new(),
                4096,
            )
            .unwrap_err();
        assert!(matches!(err, CarrierError::Denied(d) if d.reason == DenialReason::OutsideGrant));
        assert_eq!(transport.hops_sent.load(Ordering::SeqCst), 1);
    }

    // 3. Uppercase redirect scheme `HTTPS://...` and `@` in path/query succeed; real userinfo fails.
    {
        let session = CapSecSession::new(policy.clone());
        let transport = Arc::new(MockTransport {
            dns: BTreeMap::from([(
                "api.example.com".into(),
                vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))],
            )]),
            seen_requests: Mutex::new(Vec::new()),
            hops_sent: AtomicUsize::new(0),
            responder: Box::new(|req| {
                if req.url.ends_with("/users/@alice") {
                    HttpResponse {
                        status: 302,
                        headers: vec![(
                            "Location".into(),
                            "HTTPS://api.example.com/next?handle=@alice".into(),
                        )],
                        body: Vec::new(),
                    }
                } else {
                    HttpResponse {
                        status: 200,
                        headers: Vec::new(),
                        body: b"alice".to_vec(),
                    }
                }
            }),
        });
        let carrier = ExactHttpCarrier::new(session, transport.clone());
        let resp = carrier
            .fetch(
                "app",
                "https://api.example.com/users/@alice",
                "GET",
                Vec::new(),
                Vec::new(),
                4096,
            )
            .expect("@ in path and uppercase redirect scheme must succeed");
        assert_eq!(resp.body, b"alice");
        let seen = transport.seen_requests.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].url, "https://api.example.com/next?handle=@alice");

        let userinfo_err = carrier
            .fetch(
                "app",
                "https://user:pass@api.example.com/users/@alice",
                "GET",
                Vec::new(),
                Vec::new(),
                4096,
            )
            .unwrap_err();
        assert!(matches!(userinfo_err, CarrierError::InvalidInput(_)));
    }
}

#[test]
fn seeded_fs_carrier_emits_denial_sink_on_realize_path_error() {
    struct CaptureSink(Arc<Mutex<Vec<DenialRecord>>>);
    impl DenialSink for CaptureSink {
        fn on_denial(&self, record: &DenialRecord) {
            self.0.lock().unwrap().push(record.clone());
        }
    }
    struct FailingRealizeFs;
    impl FsBackend for FailingRealizeFs {
        fn realize_path(&self, _spelt_path: &str) -> Result<String, String> {
            Err("dangling symlink".into())
        }
        fn open_read(&self, _realized_path: &str) -> Result<Box<dyn std::io::Read>, String> {
            panic!("open_read must not run when realize_path fails");
        }
        fn write_string(&self, _realized_path: &str, _text: &str) -> Result<(), String> {
            panic!("write_string must not run when realize_path fails");
        }
    }

    let captured = Arc::new(Mutex::new(Vec::new()));
    let session = CapSecSession::new(build_resolved_policy())
        .with_denial_sink(Arc::new(CaptureSink(captured.clone())));
    let fs = ExactFsCarrier::new(session, Arc::new(FailingRealizeFs));

    let read_err = fs
        .read_text("app", "/sandbox/data/missing.txt", 4096)
        .unwrap_err();
    assert!(matches!(read_err, CarrierError::Denied(d) if d.reason == DenialReason::OutsideGrant));

    let write_err = fs
        .write_text("app", "/sandbox/data/missing.txt", "abc")
        .unwrap_err();
    assert!(matches!(write_err, CarrierError::Denied(d) if d.reason == DenialReason::OutsideGrant));

    let events = captured.lock().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].cap, "fs.read");
    assert_eq!(events[1].cap, "fs.write");
}
