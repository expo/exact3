//! Hostless L0 / L1 / Real door-alphabet parity for Beta Packages Slice 1, including the
//! replies and the stream items each binding emits for the same inputs (LLP 1172.008 E12).
#![forbid(unsafe_code)]

use exact_module_door::lease::{Admission, HostCoordinatorRegistry};
use exact_module_door::streams::HostClockMode;
use exact_module_door::{
    Binding, CallOrigin, DoorTraceEvent, ModuleDoor, PermissionState, SessionGrants,
};
use exact_module_doubles::{
    compare_door_traces, L0Interpreter, L0Outcome, L1Reducer, L1SessionHost, ReducerInput,
};
use exact_module_schema::{ModuleSchema, Target};
use serde_json::{json, Value as Json};
use std::collections::{BTreeMap, BTreeSet};

struct Call {
    op: &'static str,
    args: BTreeMap<String, Json>,
    gesture: bool,
}

fn call(op: &'static str, args: &[(&str, Json)]) -> Call {
    Call {
        op,
        args: args
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
        gesture: false,
    }
}

fn gesture(op: &'static str) -> Call {
    Call {
        gesture: true,
        ..call(op, &[])
    }
}

fn grants(capabilities: &[&str]) -> SessionGrants {
    let mut g = SessionGrants::default();
    for c in capabilities {
        g.allow_capability(*c);
    }
    g
}

fn bound_door(
    schema: &ModuleSchema,
    slice: &str,
    binding: Binding,
    g: &SessionGrants,
) -> ModuleDoor {
    let mut door =
        ModuleDoor::new(1, 1, Target::Ios, vec![schema.clone()], g.clone(), false).unwrap();
    door.bind_package(
        &schema.package_id,
        "default",
        binding,
        BTreeSet::from([slice.to_string()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    door
}

fn admit(door: &mut ModuleDoor, coords: &mut HostCoordinatorRegistry, pkg: &str, c: &Call) -> u64 {
    let origin = if c.gesture {
        CallOrigin::UserGesture
    } else {
        CallOrigin::App
    };
    let (ctx, admission) = door
        .admit_call(
            coords, pkg, c.op, &c.args, 1, origin, c.gesture, true, false, None, None,
        )
        .unwrap();
    assert!(matches!(admission, Admission::Acquired(_)), "{}", c.op);
    ctx.request_id
}

/// L0: the schema interpreter answers each call through the door; the door validates each
/// answer against the operation's result type.
fn l0_run(
    schema: &ModuleSchema,
    slice: &str,
    g: &SessionGrants,
    calls: &[Call],
) -> Vec<DoorTraceEvent> {
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = bound_door(schema, slice, Binding::Double, g);
    let l0 = L0Interpreter::new(schema.clone());
    for c in calls {
        let id = admit(&mut door, &mut coords, &schema.package_id, c);
        let L0Outcome::Value(v) = l0.evaluate_operation(c.op).unwrap() else {
            panic!("{}: L0 answered no value", c.op);
        };
        door.deliver_reply(&mut coords, id, &Ok(v)).unwrap();
    }
    door.destroy(&mut coords);
    door.trace().to_vec()
}

/// L1: the package's reducer answers each call through the door.
fn l1_run<R: L1Reducer>(
    schema: &ModuleSchema,
    slice: &str,
    g: &SessionGrants,
    reducer: R,
    calls: Vec<Call>,
) -> (Vec<DoorTraceEvent>, Vec<Json>) {
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = bound_door(schema, slice, Binding::Double, g);
    let mut l1 = L1SessionHost::new(&schema.package_id, "default", Binding::Double, reducer);
    for c in calls {
        let origin = if c.gesture {
            CallOrigin::UserGesture
        } else {
            CallOrigin::App
        };
        l1.call(
            &mut door,
            &mut coords,
            c.op,
            c.args,
            1,
            origin,
            c.gesture,
            true,
            None,
        )
        .unwrap();
    }
    door.destroy(&mut coords);
    let replies = l1
        .completed_replies
        .values()
        .map(|r| r.clone().expect("L1 reply"))
        .collect();
    (door.trace().to_vec(), replies)
}

fn assert_parity(pkg: &str, l0: &[DoorTraceEvent], l1: &[DoorTraceEvent], real: &[DoorTraceEvent]) {
    compare_door_traces(l0, l1).unwrap_or_else(|e| panic!("{pkg} L0/L1: {e}"));
    compare_door_traces(l1, real).unwrap_or_else(|e| panic!("{pkg} L1/Real: {e}"));
    let completed = real
        .iter()
        .filter(|e| matches!(e, DoorTraceEvent::CallCompleted { .. }))
        .count();
    assert!(completed > 0, "{pkg}: the real run completed no call");
}

fn keys(v: &Json) -> BTreeSet<String> {
    v.as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default()
}

fn device_calls() -> Vec<Call> {
    vec![call("getInfo", &[]), call("getNetwork", &[])]
}

#[test]
fn device_l0_l1_real_agree() {
    use exact_pkg_device::{native::DeviceNativeHost, schema, DeviceReducer};
    let (s, g) = (schema(), grants(&[]));
    let l0 = l0_run(&s, "core", &g, &device_calls());
    let (l1, l1_replies) = l1_run(&s, "core", &g, DeviceReducer, device_calls());
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = bound_door(&s, "core", Binding::Real, &g);
    let mut host = DeviceNativeHost::new_real(HostClockMode::HeadlessSessionClock, 0);
    let (info, net) = host.run_canonical_scenario(&mut door, &mut coords).unwrap();
    assert_parity("@exact/device", &l0, &l1, door.trace());
    assert_eq!(keys(&info), keys(&l1_replies[0]));
    assert_eq!(
        net, l1_replies[1],
        "settled wifi reads as the double's network"
    );
}

fn clipboard_calls() -> Vec<Call> {
    vec![
        call("writeText", &[("text", json!("hello exact"))]),
        gesture("readText"),
        call(
            "writeHtml",
            &[(
                "html",
                json!("<p onclick=\"x()\">Safe<script>evil()</script></p>"),
            )],
        ),
    ]
}

#[test]
fn clipboard_l0_l1_real_agree() {
    use exact_pkg_clipboard::{native::ClipboardNativeHost, schema, ClipboardReducer};
    let (s, g) = (schema(), grants(&["clipboard.read", "clipboard.write"]));
    let l0 = l0_run(&s, "core", &g, &clipboard_calls());
    let (l1, l1_replies) = l1_run(&s, "core", &g, ClipboardReducer, clipboard_calls());
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = bound_door(&s, "core", Binding::Real, &g);
    let spill = std::env::temp_dir().join(format!("exact-parity-clip-{}", std::process::id()));
    let mut host = ClipboardNativeHost::new_real(spill.clone());
    let (text, html) = host.run_canonical_scenario(&mut door, &mut coords).unwrap();
    let _ = std::fs::remove_dir_all(&spill);
    assert_parity("@exact/clipboard", &l0, &l1, door.trace());
    assert_eq!(text, l1_replies[1]);
    assert_eq!(html, l1_replies[2]);
    assert!(!html.as_str().unwrap().contains("script"), "{html}");
}

#[test]
fn keyboard_l0_l1_real_agree() {
    use exact_pkg_keyboard::{native::KeyboardNativeHost, schema, KeyboardReducer};
    let (s, g) = (schema(), grants(&[]));
    let calls = || vec![call("dismiss", &[])];
    let l0 = l0_run(&s, "core", &g, &calls());
    let (l1, l1_replies) = l1_run(&s, "core", &g, KeyboardReducer, calls());
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = bound_door(&s, "core", Binding::Real, &g);
    let mut host = KeyboardNativeHost::new_real(HostClockMode::GraphicalFrame);
    host.run_canonical_scenario(&mut door, &mut coords).unwrap();
    assert_parity("@exact/keyboard", &l0, &l1, door.trace());
    assert_eq!(l1_replies, vec![Json::Null]);
}

#[test]
fn local_server_l0_l1_real_agree() {
    use exact_pkg_local_server::{schema, server::LocalServerNativeHost, LocalServerReducer};
    let (s, g) = (schema(), grants(&["net.listen.loopback"]));
    let calls = || {
        vec![
            call(
                "bindLoopback",
                &[("host", json!("127.0.0.1")), ("port", json!(0))],
            ),
            call("closeListener", &[("listenerId", json!(1))]),
        ]
    };
    let l0 = l0_run(&s, "loopback", &g, &calls());
    let (l1, l1_replies) = l1_run(&s, "loopback", &g, LocalServerReducer, calls());
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = bound_door(&s, "loopback", Binding::Real, &g);
    let mut host = LocalServerNativeHost::new_real();
    let (bound, closed) = host.run_canonical_scenario(&mut door, &mut coords).unwrap();
    assert_parity("@exact/local-server", &l0, &l1, door.trace());
    assert_eq!(keys(&bound), keys(&l1_replies[0]));
    assert_eq!(closed, l1_replies[1]);
    assert_eq!(host.active_listener_count(), 0);
}

/// Seed: one more real call than the doubles made breaks the same parity check.
#[test]
fn seeded_extra_real_call_breaks_parity() {
    use exact_pkg_device::{native::DeviceNativeHost, schema, DeviceReducer};
    let (s, g) = (schema(), grants(&[]));
    let (l1, _) = l1_run(&s, "core", &g, DeviceReducer, device_calls());
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = bound_door(&s, "core", Binding::Real, &g);
    let mut host = DeviceNativeHost::new_real(HostClockMode::HeadlessSessionClock, 0);
    host.get_info(&mut door, &mut coords, 1).unwrap();
    host.run_canonical_scenario(&mut door, &mut coords).unwrap();
    assert!(compare_door_traces(&l1, door.trace()).is_err());
}

fn l1_stream_items<R: L1Reducer>(
    schema: &ModuleSchema,
    reducer: R,
    kind: &str,
    payload: &Json,
    stream: &str,
) -> Vec<Json> {
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = bound_door(schema, "core", Binding::Double, &grants(&[]));
    let mut l1 = L1SessionHost::new(&schema.package_id, "default", Binding::Double, reducer);
    l1.apply_input(
        &mut door,
        &mut coords,
        ReducerInput::Stimulus {
            kind: kind.into(),
            payload: payload.clone(),
        },
    )
    .unwrap();
    l1.emitted_stream_items
        .get(stream)
        .cloned()
        .unwrap_or_default()
}

fn l0_stream_items(schema: &ModuleSchema, stream: &str, payload: &Json) -> Vec<Json> {
    let mut l0 = L0Interpreter::new(schema.clone());
    l0.set_stream_series(stream, vec![(10, payload.clone())]);
    l0.drain_stream_samples(stream, 0, 26)
}

fn wifi() -> exact_pkg_device::NetworkSnapshot {
    exact_pkg_device::NetworkSnapshot {
        connection: exact_pkg_device::ConnectionKind::Wifi,
        is_internet_reachable: Some(true),
        save_data: false,
        expensive: false,
    }
}

fn real_network_items(snapshot: exact_pkg_device::NetworkSnapshot) -> Vec<Json> {
    use exact_pkg_device::native::DeviceNativeHost;
    let mut host = DeviceNativeHost::new_real(HostClockMode::HeadlessSessionClock, 0);
    host.observe_network(10, snapshot);
    host.advance_clock(26);
    host.emitted_network_changes().to_vec()
}

#[test]
fn stream_items_agree_across_l0_l1_real() {
    use exact_pkg_device::native::network_state_json;
    let device = exact_pkg_device::schema();
    let payload = network_state_json(&wifi());
    let real = real_network_items(wifi());
    assert_eq!(real, vec![payload.clone()], "one coalesced network item");
    let l1 = l1_stream_items(
        &device,
        exact_pkg_device::DeviceReducer,
        "network-change",
        &payload,
        "networkChanges",
    );
    assert_eq!(l1, real, "device L1/Real");
    assert_eq!(l0_stream_items(&device, "networkChanges", &payload), real);

    use exact_pkg_keyboard::native::{keyboard_metrics_json, KeyboardNativeHost};
    use exact_pkg_keyboard::{KeyboardCurve, KeyboardMetrics};
    let keyboard = exact_pkg_keyboard::schema();
    let metrics = KeyboardMetrics {
        visible: true,
        height_px: 312,
        duration_ms: 250,
        curve: KeyboardCurve::IosKeyboardSpring,
        focused_field_id: Some("composer".into()),
    };
    let payload = keyboard_metrics_json(&metrics);
    let mut host = KeyboardNativeHost::new_real(HostClockMode::GraphicalFrame);
    host.observe_metrics(10, metrics);
    host.on_display_frame();
    let real = host.emitted_metrics().to_vec();
    assert_eq!(real, vec![payload.clone()], "one item per frame");
    let l1 = l1_stream_items(
        &keyboard,
        exact_pkg_keyboard::KeyboardReducer,
        "keyboard-metrics",
        &payload,
        "metrics",
    );
    assert_eq!(l1, real, "keyboard L1/Real");
    assert_eq!(l0_stream_items(&keyboard, "metrics", &payload), real);
}

/// Seed: a real host reporting a different network than the double was given is refused.
#[test]
fn seeded_divergent_real_stream_item_is_refused() {
    use exact_pkg_device::native::network_state_json;
    let payload = network_state_json(&wifi());
    let l1 = l1_stream_items(
        &exact_pkg_device::schema(),
        exact_pkg_device::DeviceReducer,
        "network-change",
        &payload,
        "networkChanges",
    );
    let real = real_network_items(exact_pkg_device::NetworkSnapshot {
        save_data: true,
        ..wifi()
    });
    assert_ne!(l1, real);
}

/// A `Bytes`-returning operation refuses a `$byteLength` object in its reply,
/// and still accepts a real byte array afterwards.
#[test]
fn an_export_pdf_reply_carrying_a_byte_length_object_is_refused() {
    use exact_module_schema::{ContentionPolicy, ExecutionAffinity, OperationDecl, TypeRef};
    let mut schema = exact_pkg_device::schema();
    schema.operations.push(OperationDecl {
        name: "exportPdf".into(),
        slice: schema.slices[0].name.clone(),
        affinity: ExecutionAffinity::Pool,
        sync_from_owner: false,
        args: vec![],
        result: TypeRef::Bytes {
            max_bytes: Some(1_024),
        },
        errors: vec![],
        resources: vec![],
        coordinators: vec![],
        contention: ContentionPolicy::Queue,
        retain_lease_across_callbacks: false,
        callbacks: vec![],
        durable: None,
        grants: vec![],
        requires_user_activation: false,
        requires_foreground: false,
        doc: String::new(),
    });
    let slice = schema.slices[0].name.clone();
    let mut door = bound_door(&schema, &slice, Binding::Real, &grants(&[]));
    let mut coords = HostCoordinatorRegistry::default();
    let id = admit(
        &mut door,
        &mut coords,
        &schema.package_id,
        &call("exportPdf", &[]),
    );
    let reply = door.deliver_reply(&mut coords, id, &Ok(json!({ "$byteLength": 8 })));
    assert!(
        matches!(&reply, Err(exact_module_door::DoorError::InvalidArgument { field, .. }) if field == "result"),
        "{reply:?}"
    );
    door.deliver_reply(&mut coords, id, &Ok(json!([37, 80, 68, 70])))
        .unwrap();
}
