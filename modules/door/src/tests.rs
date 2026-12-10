use crate::lease::{Admission, HostCoordinatorRegistry};
use crate::streams::{
    HostClockMode, LatestValueStream, LossTolerantRecord, LossTolerantStream, LosslessStream,
    StreamRefusal,
};
use crate::views::ViewIncarnation;
use crate::*;
use exact_grants::{Origin, PathPrefix};
use exact_module_schema::*;
use serde_json::json;

fn all_targets(supported: &[Target]) -> Vec<TargetSupport> {
    Target::ALL
        .into_iter()
        .map(|t| TargetSupport {
            target: t,
            supported: supported.contains(&t),
            min_os: supported.contains(&t).then(|| "16.0".into()),
            refusal_reason: (!supported.contains(&t))
                .then(|| format!("{} unsupported", t.as_str())),
            binding: supported
                .contains(&t)
                .then(|| format!("impl_{}", t.as_str())),
            predicates: vec![],
            receipt_class: ReceiptClass::Unattended,
        })
        .collect()
}

pub(crate) fn door_test_schema() -> ModuleSchema {
    ModuleSchema {
        package_id: "@exact/demo".into(),
        kind: ModuleKind::FirstParty,
        version: "0.1.0".into(),
        doc: "Door test fixture schema.".into(),
        allowed_profiles: vec![],
        coordinators: vec![CoordinatorDecl {
            name: "audio-session".into(),
            policy: CoordinatorPolicy::ExclusiveLease,
        }],
        shapes: vec![],
        enums: vec![EnumDecl {
            name: "Quality".into(),
            members: vec!["low".into(), "high".into()],
            doc: "".into(),
        }],
        slices: vec![SliceDecl {
            name: "core".into(),
            link_unit: "demo_core".into(),
            shared_rust_core: None,
            host_services: vec![],
            grants: vec![GrantSpec::Capability {
                name: "demo.use".into(),
            }],
            contributions: vec![],
            required_config_keys: vec![],
            doc: "".into(),
        }],
        providers: vec![ProviderDecl {
            name: "default".into(),
            default_for_targets: vec![Target::Ios, Target::Macos],
            targets: all_targets(&[Target::Ios, Target::Macos]),
            contributions: vec![],
            required_config_keys: vec![],
        }],
        operations: vec![
            OperationDecl {
                name: "outerRetained".into(),
                slice: "core".into(),
                affinity: ExecutionAffinity::Pool,
                sync_from_owner: false,
                args: vec![FieldDecl {
                    name: "rate".into(),
                    ty: TypeRef::Int {
                        min: Some(1),
                        max: Some(100),
                    },
                    optional: false,
                    doc: "".into(),
                }],
                result: TypeRef::Bool,
                errors: vec![],
                resources: vec![
                    ResourceKey::new("@exact/demo", "b"),
                    ResourceKey::new("@exact/demo", "a"),
                ],
                coordinators: vec!["audio-session".into()],
                contention: ContentionPolicy::Queue,
                retain_lease_across_callbacks: true,
                callbacks: vec![CallbackDecl {
                    name: "onStep".into(),
                    args: vec![],
                    result: TypeRef::Bool,
                    budget_ms: 50,
                    allowed_reentrant_ops: vec!["innerAllowed".into()],
                }],
                durable: None,
                grants: vec![],
                requires_user_activation: false,
                requires_foreground: false,
                doc: "".into(),
            },
            OperationDecl {
                name: "innerAllowed".into(),
                slice: "core".into(),
                affinity: ExecutionAffinity::Pool,
                sync_from_owner: false,
                args: vec![],
                result: TypeRef::Unit,
                errors: vec![],
                resources: vec![ResourceKey::new("@exact/demo", "a")],
                coordinators: vec![],
                contention: ContentionPolicy::Queue,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![],
                requires_user_activation: false,
                requires_foreground: false,
                doc: "".into(),
            },
            OperationDecl {
                name: "undeclaredInner".into(),
                slice: "core".into(),
                affinity: ExecutionAffinity::Pool,
                sync_from_owner: false,
                args: vec![],
                result: TypeRef::Unit,
                errors: vec![],
                resources: vec![ResourceKey::new("@exact/demo", "a")],
                coordinators: vec![],
                contention: ContentionPolicy::Queue,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![],
                requires_user_activation: false,
                requires_foreground: false,
                doc: "".into(),
            },
            OperationDecl {
                name: "expandingOp".into(),
                slice: "core".into(),
                affinity: ExecutionAffinity::Pool,
                sync_from_owner: false,
                args: vec![],
                result: TypeRef::Unit,
                errors: vec![],
                resources: vec![ResourceKey::new("@exact/demo", "c")],
                coordinators: vec![],
                contention: ContentionPolicy::Busy,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![],
                requires_user_activation: false,
                requires_foreground: false,
                doc: "".into(),
            },
            OperationDecl {
                name: "readScopedFile".into(),
                slice: "core".into(),
                affinity: ExecutionAffinity::Main,
                sync_from_owner: false,
                args: vec![
                    FieldDecl {
                        name: "path".into(),
                        ty: TypeRef::String {
                            max_bytes: Some(256),
                        },
                        optional: false,
                        doc: "".into(),
                    },
                    FieldDecl {
                        name: "url".into(),
                        ty: TypeRef::String {
                            max_bytes: Some(256),
                        },
                        optional: false,
                        doc: "".into(),
                    },
                ],
                result: TypeRef::String { max_bytes: None },
                errors: vec![],
                resources: vec![],
                coordinators: vec![],
                contention: ContentionPolicy::Queue,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![
                    GrantSpec::PathPrefix {
                        capability: "fs.read".into(),
                        arg: "path".into(),
                    },
                    GrantSpec::UrlOrigin {
                        capability: "net.fetch".into(),
                        arg: "url".into(),
                    },
                ],
                requires_user_activation: true,
                requires_foreground: true,
                doc: "".into(),
            },
        ],
        published_values: vec![],
        streams: vec![],
        views: vec![],
        activation_roots: vec![
            ActivationRoot {
                id: "boot-unsafe".into(),
                slice: "core".into(),
                kind: ActivationKind::Boot,
                prewarm_safe: false,
                delegate_hook: None,
            },
            ActivationRoot {
                id: "boot-safe".into(),
                slice: "core".into(),
                kind: ActivationKind::Boot,
                prewarm_safe: true,
                delegate_hook: None,
            },
        ],
    }
}

fn make_door(target: Target, binding: Binding) -> (ModuleDoor, HostCoordinatorRegistry) {
    let mut grants = SessionGrants::default();
    grants.allow_capability("demo.use");
    grants.allow_path_prefix("fs.read", PathPrefix::new("app:/allowed").unwrap());
    grants.allow_url_origin("net.fetch", Origin::new("https", "api.example", 443));
    let mut door = ModuleDoor::new(1, 1, target, vec![door_test_schema()], grants, true).unwrap();
    door.bind_package(
        "@exact/demo",
        "default",
        binding,
        BTreeSet::from(["core".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    let mut coords = HostCoordinatorRegistry::default();
    coords.register(
        ResourceKey::new("coordinator:@exact/demo", "audio-session"),
        CoordinatorPolicy::ExclusiveLease,
    );
    (door, coords)
}

#[test]
fn four_way_reentrant_dispatch_stale_lease_and_lease_free_cancellation() {
    let (mut door, mut coords) = make_door(Target::Ios, Binding::Double);
    let args = BTreeMap::from([("rate".into(), json!(44))]);

    // 1. Outer call acquires resources in canonical order and retains lease across callback.
    let (outer_ctx, outer_adm) = door
        .admit_call(
            &mut coords,
            "@exact/demo",
            "outerRetained",
            &args,
            10,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )
        .unwrap();
    let Admission::Acquired(outer_lease) = outer_adm else {
        panic!("expected acquired lease");
    };
    let auth = door.issue_callback_authority(outer_ctx.request_id).unwrap();
    assert_eq!(auth.lease_id, Some(outer_lease));

    // Way 1: Declared reentrant subset call inherits outer lease.
    let (inner_ctx, inner_adm) = door
        .admit_call(
            &mut coords,
            "@exact/demo",
            "innerAllowed",
            &BTreeMap::new(),
            10,
            CallOrigin::App,
            false,
            true,
            false,
            auth.lease_id,
            None,
        )
        .unwrap();
    assert_eq!(inner_adm, Admission::Inherited(outer_lease));
    door.complete_call(&mut coords, inner_ctx.request_id, true)
        .unwrap();

    // Way 3a: Undeclared edge with active parentLease → ReentrancyError.
    let err = door
        .admit_call(
            &mut coords,
            "@exact/demo",
            "undeclaredInner",
            &BTreeMap::new(),
            10,
            CallOrigin::App,
            false,
            true,
            false,
            auth.lease_id,
            None,
        )
        .unwrap_err();
    assert!(matches!(err, DoorError::ReentrancyError { .. }), "{err:?}");

    // Way 3b: Cross-resource expansion outside outer lease → ReentrancyError.
    let err = door
        .admit_call(
            &mut coords,
            "@exact/demo",
            "expandingOp",
            &BTreeMap::new(),
            10,
            CallOrigin::App,
            false,
            true,
            false,
            auth.lease_id,
            None,
        )
        .unwrap_err();
    assert!(matches!(err, DoorError::ReentrancyError { .. }), "{err:?}");

    // Way 4: Non-reentrant contender queues in door, then cancels cleanly WITHOUT acquiring held lease.
    let (queued_ctx, queued_adm) = door
        .admit_call(
            &mut coords,
            "@exact/demo",
            "innerAllowed",
            &BTreeMap::new(),
            10,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )
        .unwrap();
    assert!(matches!(queued_adm, Admission::Queued(_)));
    assert_eq!(door.leases.queued_len(), 1);
    assert!(door
        .cancel_call(&mut coords, queued_ctx.request_id)
        .is_empty());
    assert_eq!(door.leases.queued_len(), 0);

    // Complete outer call, releasing lease.
    door.complete_call(&mut coords, outer_ctx.request_id, false)
        .unwrap();

    // Way 2: Reentrant call with released parentLease → StaleLease.
    let err = door
        .admit_call(
            &mut coords,
            "@exact/demo",
            "innerAllowed",
            &BTreeMap::new(),
            10,
            CallOrigin::App,
            false,
            true,
            false,
            Some(outer_lease),
            None,
        )
        .unwrap_err();
    assert_eq!(
        err,
        DoorError::StaleLease {
            lease_id: outer_lease.0
        }
    );
}

#[test]
fn non_reentrant_suspension_detects_stale_lease_after_intervening_mutation() {
    let (mut door, mut coords) = make_door(Target::Ios, Binding::Double);
    let r = BTreeSet::from([ResourceKey::new("@exact/demo", "a")]);
    let Admission::Acquired(l1) = door
        .leases
        .admit(
            &mut coords,
            1,
            1,
            "op1",
            &r,
            ContentionPolicy::Queue,
            false,
            BTreeSet::new(),
            None,
        )
        .unwrap()
    else {
        panic!("expected acquired");
    };
    let (token, _) = door.leases.suspend_non_reentrant(&mut coords, l1).unwrap();

    // Another operation mutates resource `a` while op1 is suspended.
    let Admission::Acquired(l2) = door
        .leases
        .admit(
            &mut coords,
            1,
            2,
            "op2",
            &r,
            ContentionPolicy::Queue,
            false,
            BTreeSet::new(),
            None,
        )
        .unwrap()
    else {
        panic!("expected acquired");
    };
    door.leases.release(&mut coords, l2, true);

    // op1 attempts to resume → StaleLease (E2).
    let err = door
        .leases
        .resume_non_reentrant(&mut coords, 1, "op1", &token, ContentionPolicy::Queue)
        .unwrap_err();
    assert!(matches!(err, DoorError::StaleLease { .. }), "{err:?}");
}

#[test]
fn seeded_double_cannot_widen_declared_support_and_real_refuses_fallback() {
    let (mut door, mut coords) = make_door(Target::Linux, Binding::Double);
    // On Linux, @exact/demo is a DeclaredRefusal even under Binding::Double!
    let avail = door.availability("@exact/demo", "core", &BTreeMap::new());
    assert!(!avail.is_callable());
    let err = door
        .admit_call(
            &mut coords,
            "@exact/demo",
            "innerAllowed",
            &BTreeMap::new(),
            1,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )
        .unwrap_err();
    assert!(matches!(err, DoorError::DeclaredRefusal { .. }), "{err:?}");

    // Seeded mutation check: if a defective door let doubles widen support, availability flips callable.
    door.seed_allow_double_widen_support = true;
    assert!(door
        .availability("@exact/demo", "core", &BTreeMap::new())
        .is_callable());

    // Binding::Real refuses unsupported target at bind time with zero fallback to double.
    let mut real_door = ModuleDoor::new(
        2,
        1,
        Target::Linux,
        vec![door_test_schema()],
        SessionGrants::default(),
        false,
    )
    .unwrap();
    let err = real_door
        .bind_package(
            "@exact/demo",
            "default",
            Binding::Real,
            BTreeSet::from(["core".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap_err();
    assert!(matches!(err, DoorError::ProviderFallbackRefused { .. }));
}

#[test]
fn door_enforces_path_url_scopes_activation_foreground_sync_main_and_ranges() {
    let (mut door, mut coords) = make_door(Target::Ios, Binding::Double);

    // Sync owner call to main-bound op refused.
    let good_args = BTreeMap::from([
        ("path".into(), json!("app:/allowed/note.txt")),
        ("url".into(), json!("https://api.example/v1")),
    ]);
    assert!(matches!(
        door.admit_call(
            &mut coords,
            "@exact/demo",
            "readScopedFile",
            &good_args,
            1,
            CallOrigin::UserGesture,
            true,
            true,
            true,
            None,
            None
        ),
        Err(DoorError::SyncMainCallRefused { .. })
    ));

    // Path prefix escape refused (whole-component prefix check: `app:/allowed2` != `app:/allowed`).
    let escape_args = BTreeMap::from([
        ("path".into(), json!("app:/allowed2/secret.txt")),
        ("url".into(), json!("https://api.example/v1")),
    ]);
    assert!(matches!(
        door.admit_call(
            &mut coords,
            "@exact/demo",
            "readScopedFile",
            &escape_args,
            1,
            CallOrigin::UserGesture,
            true,
            true,
            false,
            None,
            None
        ),
        Err(DoorError::PathScopeDenied { .. })
    ));

    // Out-of-scope URL origin refused.
    let bad_url = BTreeMap::from([
        ("path".into(), json!("app:/allowed/note.txt")),
        ("url".into(), json!("https://evil.example/v1")),
    ]);
    assert!(matches!(
        door.admit_call(
            &mut coords,
            "@exact/demo",
            "readScopedFile",
            &bad_url,
            1,
            CallOrigin::UserGesture,
            true,
            true,
            false,
            None,
            None
        ),
        Err(DoorError::UrlScopeDenied { .. })
    ));

    // Missing user activation or foreground refused.
    assert!(matches!(
        door.admit_call(
            &mut coords,
            "@exact/demo",
            "readScopedFile",
            &good_args,
            1,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None
        ),
        Err(DoorError::UserActivationRequired { .. })
    ));
    assert!(matches!(
        door.admit_call(
            &mut coords,
            "@exact/demo",
            "readScopedFile",
            &good_args,
            1,
            CallOrigin::UserGesture,
            true,
            false,
            false,
            None,
            None
        ),
        Err(DoorError::ForegroundRequired { .. })
    ));

    // Out-of-range integer refused by door.
    let bad_rate = BTreeMap::from([("rate".into(), json!(999))]);
    assert!(matches!(
        door.admit_call(
            &mut coords,
            "@exact/demo",
            "outerRetained",
            &bad_rate,
            1,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None
        ),
        Err(DoorError::InvalidArgument { .. })
    ));
}

#[test]
fn three_stream_contracts_honor_idle_zero_ticks_e11_e12_and_gap_retention() {
    // 1. LatestValue headless: zero idle ticks, one-shot pending deadline.
    let mut lv = LatestValueStream::<i32>::new(HostClockMode::HeadlessSessionClock, 16);
    assert_eq!(lv.armed_deadline_ms(), None);
    assert_eq!(lv.on_clock(100), None);
    lv.push(10, 1);
    lv.push(15, 2);
    lv.push(20, 3);
    assert_eq!(lv.armed_deadline_ms(), Some(26));
    assert_eq!(lv.on_clock(25), None);
    assert_eq!(lv.on_clock(26), Some(3));
    assert_eq!(lv.armed_deadline_ms(), None); // Zero recurring idle ticks!

    // 2. Lossless: E11 suspension retains batch unconsumed; E12 commit refusal preserves original cause; overflow is distinct.
    let mut ll = LosslessStream::<u32>::new(2);
    ll.push(10).unwrap();
    ll.push(20).unwrap();
    assert_eq!(
        ll.drain_batch(2, |_| Err(StreamRefusal::DoorSuspended))
            .unwrap(),
        0
    );
    assert_eq!(ll.pending_len(), 2); // Retained intact across E11 suspension!
    let mut seen = Vec::new();
    assert_eq!(
        ll.drain_batch(1, |b| {
            seen.extend_from_slice(b);
            Ok(())
        })
        .unwrap(),
        1
    );
    assert_eq!(seen, vec![10]);
    let err = ll
        .drain_batch(1, |_| {
            Err(StreamRefusal::CommitRefused("owner-retired".into()))
        })
        .unwrap_err();
    assert_eq!(
        err,
        DoorError::CommitRefused {
            cause: "owner-retired".into()
        }
    ); // Never rewritten to OverflowError!

    let mut ll_over = LosslessStream::<u32>::new(1);
    ll_over.push(1).unwrap();
    assert_eq!(
        ll_over.push(2).unwrap_err(),
        DoorError::OverflowError { capacity: 1 }
    );

    // 3. LossTolerant: Gap retained across E11 suspension and delivered in order on resume.
    let mut lt = LossTolerantStream::<u32>::new(2);
    lt.push(100); // seq 1
    lt.push(200); // seq 2
    lt.push(300); // sheds seq 1 -> Gap(1..1)
    lt.push(400); // sheds seq 2 -> Gap(1..2)
    assert!(lt.has_pending_gap());
    // Suspended at door: Gap MUST stay retained.
    assert_eq!(
        lt.drain_batch(4, |_| Err(StreamRefusal::DoorSuspended))
            .unwrap(),
        0
    );
    assert!(lt.has_pending_gap());
    let mut out = Vec::new();
    lt.drain_batch(4, |recs| {
        out.extend_from_slice(recs);
        Ok(())
    })
    .unwrap();
    assert_eq!(
        out,
        vec![
            LossTolerantRecord::Gap {
                dropped_count: 2,
                first_lost_seq: 1,
                last_lost_seq: 2,
                delivery_seq: 1,
            },
            LossTolerantRecord::Item {
                producer_seq: 3,
                delivery_seq: 2,
                value: 300,
            },
            LossTolerantRecord::Item {
                producer_seq: 4,
                delivery_seq: 3,
                value: 400,
            },
        ]
    );
}

#[test]
fn two_gate_view_commands_honor_commit_mount_retire_and_closed_replay() {
    let (mut door, _) = make_door(Target::Ios, Binding::Double);
    let view = ViewIncarnation {
        session_id: 1,
        generation: 1,
        view_id: 7,
        incarnation: 1,
    };

    // Refused commit records nothing.
    assert!(door
        .record_view_command(false, view, 2, "shutter", json!({}), ViewReplayPolicy::Once)
        .is_none());

    // Accepted commit records Gate 1 intents; Gate 2 holds them until mount revision 2 is acknowledged.
    door.record_view_command(true, view, 2, "shutter", json!({}), ViewReplayPolicy::Once);
    door.record_view_command(
        true,
        view,
        2,
        "setMode",
        json!({"m":"hdr"}),
        ViewReplayPolicy::ReplaySafe,
    );
    door.record_view_command(
        true,
        view,
        2,
        "setZoom",
        json!({"z":1.5}),
        ViewReplayPolicy::CoalesceLatest,
    );
    door.record_view_command(
        true,
        view,
        2,
        "setZoom",
        json!({"z":2.5}),
        ViewReplayPolicy::CoalesceLatest,
    );

    assert!(door.acknowledge_view_mount(view, 1).is_empty());
    let delivered = door.acknowledge_view_mount(view, 2);
    assert_eq!(delivered.len(), 3); // shutter, setMode, and coalesced latest setZoom(2.5)
    assert_eq!(delivered[2].payload, json!({"z": 2.5}));

    // Replay for checkpoint restore: ReplaySafe in order + latest CoalesceLatest, NEVER Once!
    let replayed = door.views.replay_for_restore(view);
    assert_eq!(replayed.len(), 2);
    assert_eq!(replayed[0].command_name, "setMode");
    assert_eq!(replayed[1].command_name, "setZoom");
    assert_eq!(replayed[1].payload, json!({"z": 2.5}));

    // Undelivered command on retired incarnation is discarded and logged.
    door.record_view_command(
        true,
        view,
        3,
        "setMode",
        json!({"m":"night"}),
        ViewReplayPolicy::ReplaySafe,
    );
    let discarded = door.retire_view(view);
    assert_eq!(discarded.len(), 1);
    assert_eq!(discarded[0].command_name, "setMode");
}

#[test]
fn prewarm_deferral_stale_callback_cross_binding_handles_and_two_session_isolation() {
    let (mut s1, mut coords) = make_door(Target::Ios, Binding::Double);
    // ActivePrewarm=1 defers prewarm_safe=false boot root, runs prewarm_safe=true immediately.
    s1.run_opted_in_activations(&[
        ("@exact/demo".into(), "boot-unsafe".into()),
        ("@exact/demo".into(), "boot-safe".into()),
    ]);
    assert!(s1.is_activation_started("@exact/demo", "boot-safe"));
    assert!(!s1.is_activation_started("@exact/demo", "boot-unsafe"));
    let started = s1.end_prewarm();
    assert_eq!(started, vec![("@exact/demo".into(), "boot-unsafe".into())]);
    assert!(s1.is_activation_started("@exact/demo", "boot-unsafe"));

    // Busy accounting (`clock data` vs timers).
    let b = s1.begin_busy("encode-chunk");
    assert!(s1.has_runnable_busy_work());
    assert!(s1.end_busy(b));
    assert!(!s1.has_runnable_busy_work());

    // Cross-binding handle check: a Double handle cannot enter a Real consumer without an explicit bridge.
    let h = s1.handles.allocate(
        "media-track",
        "@exact/demo",
        "default",
        Binding::Double,
        1,
        1,
    );
    assert!(matches!(
        s1.handles
            .validate_for_consumer(h, "media-track", 1, 1, Binding::Real, false),
        Err(DoorError::HandleMismatch { .. })
    ));
    assert!(s1
        .handles
        .validate_for_consumer(h, "media-track", 1, 1, Binding::Real, true)
        .is_ok());

    // Stale generation callback dropped & journaled; destroy() releases coordinator for session 2.
    let (ctx, _) = s1
        .admit_call(
            &mut coords,
            "@exact/demo",
            "outerRetained",
            &BTreeMap::from([("rate".into(), json!(10))]),
            1,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )
        .unwrap();
    let auth = s1.issue_callback_authority(ctx.request_id).unwrap();
    s1.advance_generation();
    assert!(matches!(
        s1.deliver_callback(auth, "onStep"),
        Err(DoorError::CallbackStale { .. })
    ));

    // Session 2 blocked by Session 1's exclusive coordinator until Session 1 destroys.
    let mut grants2 = SessionGrants::default();
    grants2.allow_capability("demo.use");
    let mut s2 =
        ModuleDoor::new(2, 1, Target::Ios, vec![door_test_schema()], grants2, false).unwrap();
    s2.bind_package(
        "@exact/demo",
        "default",
        Binding::Double,
        BTreeSet::from(["core".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    let (_, adm2) = s2
        .admit_call(
            &mut coords,
            "@exact/demo",
            "outerRetained",
            &BTreeMap::from([("rate".into(), json!(10))]),
            1,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )
        .unwrap();
    assert!(matches!(adm2, Admission::Queued(_)));

    let released = s1.destroy(&mut coords);
    assert_eq!(released, vec![h]);
    assert_eq!(
        coords.active_holders(&ResourceKey::new(
            "coordinator:@exact/demo",
            "audio-session"
        )),
        0
    );
}

#[test]
fn retiring_a_stale_generation_call_releases_its_lease() {
    let (mut door, mut coords) = make_door(Target::Ios, Binding::Double);
    let args = BTreeMap::from([("rate".into(), json!(10))]);
    let admit = |door: &mut ModuleDoor, coords: &mut HostCoordinatorRegistry| {
        door.admit_call(
            coords,
            "@exact/demo",
            "outerRetained",
            &args,
            1,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )
        .unwrap()
    };
    let (old, adm) = admit(&mut door, &mut coords);
    assert!(matches!(adm, Admission::Acquired(_)));
    // A call of the current generation is never retired.
    assert!(!door.retire_stale_call(&mut coords, old.request_id));

    door.advance_generation();
    let (next, adm) = admit(&mut door, &mut coords);
    assert!(
        matches!(adm, Admission::Queued(_)),
        "the old generation's lease still holds the resource"
    );
    assert!(door.retire_stale_call(&mut coords, old.request_id));
    assert!(!door.retire_stale_call(&mut coords, old.request_id));
    assert!(!door.retire_stale_call(&mut coords, next.request_id));
    // The queued call was granted the released lease and completes.
    let auth = door.issue_callback_authority(next.request_id).unwrap();
    assert!(auth.lease_id.is_some());
    door.complete_call(&mut coords, next.request_id, false)
        .unwrap();
    let (_, adm) = admit(&mut door, &mut coords);
    assert!(matches!(adm, Admission::Acquired(_)));
}

#[test]
fn retiring_a_stale_queued_call_leaves_the_lease_queue() {
    let (mut door, mut coords) = make_door(Target::Ios, Binding::Double);
    let args = BTreeMap::from([("rate".into(), json!(10))]);
    let admit = |door: &mut ModuleDoor, coords: &mut HostCoordinatorRegistry| {
        door.admit_call(
            coords,
            "@exact/demo",
            "outerRetained",
            &args,
            1,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )
        .unwrap()
    };
    let (a, adm) = admit(&mut door, &mut coords);
    assert!(matches!(adm, Admission::Acquired(_)));
    let (b, adm) = admit(&mut door, &mut coords);
    assert!(matches!(adm, Admission::Queued(_)));

    door.advance_generation();
    // B is retired while still queued behind A, before A releases.
    assert!(door.retire_stale_call(&mut coords, b.request_id));
    door.complete_call(&mut coords, a.request_id, false)
        .unwrap();
    // No lease went to the retired waiter, so a third call takes the resource at once.
    let (c, adm) = admit(&mut door, &mut coords);
    assert!(
        matches!(adm, Admission::Acquired(_)),
        "the retired waiter must not hold the released lease"
    );
    door.complete_call(&mut coords, c.request_id, false)
        .unwrap();
    assert_eq!(door.pending_call_count(), 0);
}

fn admit_outer(door: &mut ModuleDoor, coords: &mut HostCoordinatorRegistry) -> (u64, Admission) {
    let args = BTreeMap::from([("rate".into(), json!(10))]);
    let (ctx, adm) = door
        .admit_call(
            coords,
            "@exact/demo",
            "outerRetained",
            &args,
            1,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )
        .unwrap();
    (ctx.request_id, adm)
}

#[test]
fn cancelling_a_granted_waiter_before_it_runs_releases_its_lease() {
    let (mut door, mut coords) = make_door(Target::Ios, Binding::Double);
    let (holder, adm) = admit_outer(&mut door, &mut coords);
    assert!(matches!(adm, Admission::Acquired(_)));
    let (waiter, adm) = admit_outer(&mut door, &mut coords);
    assert!(matches!(adm, Admission::Queued(_)));

    // The holder settles and the door grants its lease to the waiter.
    let woken = door.complete_call(&mut coords, holder, false).unwrap();
    assert_eq!(woken.iter().map(|w| w.0).collect::<Vec<_>>(), vec![waiter]);
    // The waiter is cancelled before its host runs it.
    assert!(door.cancel_call(&mut coords, waiter).is_empty());
    assert_eq!(
        door.complete_call(&mut coords, waiter, false),
        Err(DoorError::Cancelled { request_id: waiter })
    );

    let (third, adm) = admit_outer(&mut door, &mut coords);
    assert!(
        matches!(adm, Admission::Acquired(_)),
        "the cancelled waiter must not keep the lease it was granted: {adm:?}"
    );
    door.complete_call(&mut coords, third, false).unwrap();
    assert_eq!(door.pending_call_count(), 0);
}

#[test]
fn cancelling_a_granted_waiter_returns_the_successor_it_wakes() {
    let (mut door, mut coords) = make_door(Target::Ios, Binding::Double);
    let (holder, _) = admit_outer(&mut door, &mut coords);
    let (first, _) = admit_outer(&mut door, &mut coords);
    let (second, adm) = admit_outer(&mut door, &mut coords);
    assert!(matches!(adm, Admission::Queued(_)));

    door.complete_call(&mut coords, holder, false).unwrap();
    let woken = door.cancel_call(&mut coords, first);
    assert_eq!(woken.iter().map(|w| w.0).collect::<Vec<_>>(), vec![second]);
    let auth = door.issue_callback_authority(second).unwrap();
    assert_eq!(auth.lease_id, Some(woken[0].1));
    assert!(door
        .complete_call(&mut coords, second, false)
        .unwrap()
        .is_empty());

    let (_, adm) = admit_outer(&mut door, &mut coords);
    assert!(matches!(adm, Admission::Acquired(_)));
}

#[test]
fn seeded_non_user_origins_cannot_open_interactive_auth_even_with_spoofed_flags() {
    let (mut door, mut coords) = make_door(Target::Ios, Binding::Double);
    let good_args = BTreeMap::from([
        ("path".into(), json!("app:/allowed/note.txt")),
        ("url".into(), json!("https://api.example/v1")),
    ]);

    // Tool, SystemWake, and Internal origins MUST be refused for user-activated operations
    // (such as openAuthSession) even if a caller passes user_activation=true, foreground=true.
    for origin in [
        CallOrigin::Tool,
        CallOrigin::SystemWake,
        CallOrigin::Internal,
    ] {
        let res = door.admit_call(
            &mut coords,
            "@exact/demo",
            "readScopedFile",
            &good_args,
            1,
            origin,
            true,
            true,
            false,
            None,
            None,
        );
        assert!(
            matches!(res, Err(DoorError::UserActivationRequired { .. })),
            "origin {origin:?} must be refused for interactive user-activated op, got {res:?}"
        );
    }

    // App and UserGesture with genuine user_activation=true, foreground=true are still admitted.
    let (ctx, _) = door
        .admit_call(
            &mut coords,
            "@exact/demo",
            "readScopedFile",
            &good_args,
            1,
            CallOrigin::UserGesture,
            true,
            true,
            false,
            None,
            None,
        )
        .unwrap();
    door.complete_call(&mut coords, ctx.request_id, false)
        .unwrap();
}
