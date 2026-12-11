use super::*;
use exact_module_schema::closure::{
    solve_closure, AppModulePlan, ArtifactKind, ArtifactPlan, EmbedMode, SymbolRef,
};
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn local_only_links_zero_push_entitlements_and_remote_tap_without_navigate_is_preserved() {
    let s = schema();
    s.validate().unwrap();

    // Closure-scoped P9 check: local-only app gets zero aps-environment / NSE / push grants.
    let plan = AppModulePlan {
        app_id: "app.example".into(),
        target: Target::Ios,
        profile: DistributionProfile::AppStore,
        embed_mode: EmbedMode::Standalone,
        selected_providers: BTreeMap::new(),
        config_values: BTreeMap::new(),
        acknowledged_privileged: BTreeSet::new(),
        artifacts: vec![ArtifactPlan {
            kind: ArtifactKind::MainExecutable,
            id: "main".into(),
            reached_symbols: vec![SymbolRef::Operation {
                package_id: PACKAGE_ID.into(),
                name: "scheduleLocal".into(),
            }],
            link_ahead_slices: vec![],
            opted_in_activation_roots: vec![],
        }],
    };
    let local_only = solve_closure(&[&s], &plan).unwrap();
    assert!(local_only
        .linked_slices
        .iter()
        .all(|u| !u.link_unit.contains("push")));
    assert!(!local_only.contributions.iter().any(
        |c| matches!(c, BundleContribution::Entitlement { key, .. } if key == "aps-environment")
    ));
    assert!(local_only.embed.extension_targets.is_empty());

    // Cooperative hooks never claim sole delegate ownership.
    assert!(COOPERATIVE_HOOKS.iter().all(|h| h.cooperative_only));

    let mut center = NotificationCenterCore::default();
    center
        .upsert_channel("alerts", "Alerts", 4, Some("chime.caf".into()), true)
        .unwrap();
    center
        .schedule_local(LocalNotification {
            id: "n-1".into(),
            channel_id: "alerts".into(),
            title: "Reminder".into(),
            body: "Check status".into(),
            trigger: LocalTrigger::Calendar {
                hour: 9,
                minute: 30,
                repeats: true,
            },
            attachment_uri: None,
            data: json!({"item": 7}),
        })
        .unwrap();
    assert_eq!(center.delivered_ids(), vec!["n-1".to_string()]);
    assert!(center.clear_delivered("n-1"));

    // Remote push subscription + silent wake + tap WITHOUT `navigate` preserved (LLP 1172.016 E8).
    let sub = center
        .subscribe_push("apns-hex-token", Some(ApnsEnvironment::Sandbox), None)
        .unwrap();
    assert_eq!(sub.apns_environment, Some(ApnsEnvironment::Sandbox));

    let woke = center
        .receive_remote_push(RemotePushPayload {
            id: "push-silent-1".into(),
            content_available: true,
            title: None,
            navigate: None,
            data: json!({"sync": true}),
        })
        .unwrap();
    assert!(woke);
    assert_eq!(center.drain_silent_wakes().len(), 1);

    // Background action (`foreground: false`) and remote tap lacking `navigate` both delivered.
    center
        .handle_tap_or_action(NotificationActionEvent {
            notification_id: "push-1".into(),
            action_id: "mark-read".into(),
            foreground: false,
            navigate: None,
            data: json!({"thread": "t1"}),
        })
        .unwrap();
    let actions = center.drain_actions();
    assert_eq!(actions.len(), 1);
    let item: Json = serde_json::from_str(actions[0].as_str().unwrap()).unwrap();
    assert_eq!(item["foreground"], json!(false));
    assert!(item["navigate"].is_null());

    center.unsubscribe_push().unwrap();
    center.destroy();
}

#[test]
fn seeded_refuses_invalid_triggers_bad_vapid_and_post_destroy_calls() {
    let mut center = NotificationCenterCore::default();

    assert!(matches!(
        center.schedule_local(LocalNotification {
            id: "bad-repeat".into(),
            channel_id: "default".into(),
            title: "Too fast".into(),
            body: String::new(),
            trigger: LocalTrigger::AfterDelayMs {
                delay_ms: 5_000,
                repeats: true,
            },
            attachment_uri: None,
            data: Json::Null,
        }),
        Err(NotificationError::InvalidTrigger(_))
    ));

    assert_eq!(
        center.subscribe_push("tok", None, Some("short!bad".into())),
        Err(NotificationError::InvalidVapidKey)
    );
    assert_eq!(
        center.unsubscribe_push(),
        Err(NotificationError::NotSubscribed)
    );

    center.destroy();
    assert_eq!(
        center.upsert_channel("c2", "C2", 3, None, false),
        Err(NotificationError::Destroyed)
    );
}

#[test]
fn native_local_reminders_trace_parity_two_session_isolation_and_tap_to_url() {
    use crate::native::{
        validate_tap_url, DoorCallOutcome, LocalReminder, NativeNotificationsHost,
    };
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{Binding, CallOrigin, ModuleDoor, PermissionState, SessionGrants};
    use exact_module_doubles::{compare_door_traces, L0Interpreter, L1SessionHost};

    // L0 schema evaluation agrees with unit result for scheduleLocal.
    let l0 = L0Interpreter::new(schema());
    assert!(matches!(
        l0.evaluate_operation("scheduleLocal").unwrap(),
        exact_module_doubles::L0Outcome::Value(Json::Null)
    ));

    // L1 double vs Real door-alphabet trace parity (LLP 1172.008 E12).
    let mut grants = SessionGrants::default();
    grants.allow_capability("notifications.deliver");

    let mut door_l1 =
        ModuleDoor::new(1, 1, Target::Ios, vec![schema()], grants.clone(), false).unwrap();
    door_l1
        .bind_package(
            PACKAGE_ID,
            "default",
            Binding::Double,
            BTreeSet::from(["local".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
    let mut coords_l1 = HostCoordinatorRegistry::default();
    let mut host_l1 =
        L1SessionHost::new(PACKAGE_ID, "default", Binding::Double, NotificationsReducer);

    let mut door_real = ModuleDoor::new(2, 1, Target::Ios, vec![schema()], grants, false).unwrap();
    door_real
        .bind_package(
            PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["local".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
    let mut coords_real = HostCoordinatorRegistry::default();
    let mut host_real = NativeNotificationsHost::new(
        2,
        1,
        vec!["https".into(), "exact-notes".into()],
        vec!["notes.example".into()],
    );

    let args = BTreeMap::from([
        ("id".into(), json!("note-remind-1")),
        ("title".into(), json!("Review Beta Notes")),
    ]);
    host_l1
        .call(
            &mut door_l1,
            &mut coords_l1,
            "scheduleLocal",
            args.clone(),
            1,
            CallOrigin::App,
            false,
            true,
            None,
        )
        .unwrap();
    let real_out = host_real
        .call_through_door(
            &mut door_real,
            &mut coords_real,
            "scheduleLocal",
            args,
            1,
            CallOrigin::App,
        )
        .unwrap();
    assert_eq!(real_out, DoorCallOutcome::Settled(Json::Null, vec![]));
    compare_door_traces(door_l1.trace(), door_real.trace()).unwrap();

    // Stream parity: the L1 item is derived from the typed event by the reducer, and must
    // equal what the Real host emits for the same tap.
    let tap_event = NotificationActionEvent {
        notification_id: "note-remind-1".into(),
        action_id: "default".into(),
        foreground: true,
        navigate: Some("https://notes.example/n/1".into()),
        data: Json::Null,
    };
    host_l1
        .apply_input(
            &mut door_l1,
            &mut coords_l1,
            ReducerInput::Stimulus {
                kind: "actions".into(),
                payload: serde_json::to_value(&tap_event).unwrap(),
            },
        )
        .unwrap();
    host_real
        .deliver_tap(
            "note-remind-1",
            "default",
            true,
            Some("https://notes.example/n/1".into()),
        )
        .unwrap();
    let real_items = host_real.drain_actions();
    assert_eq!(
        host_l1.emitted_stream_items.get("actions").unwrap(),
        &real_items
    );
    assert_eq!(
        real_items,
        vec![Json::String(
            r#"{"notificationId":"note-remind-1","actionId":"default","foreground":true,"navigate":"https://notes.example/n/1","data":null}"#
                .into()
        )]
    );

    // Tap-to-URL scheduling, routing, and two-session isolation.
    let mut sess_a = NativeNotificationsHost::new(
        10,
        1,
        vec!["https".into(), "exact-notes".into()],
        vec!["notes.example".into()],
    );
    let mut sess_b = NativeNotificationsHost::new(
        20,
        1,
        vec!["https".into(), "exact-notes".into()],
        vec!["notes.example".into()],
    );
    assert_ne!(
        sess_a.scoped_identifier("r1"),
        sess_b.scoped_identifier("r1")
    );
    assert_eq!(
        validate_tap_url(
            "https://notes.example/n/42",
            &["https".into()],
            &["notes.example".into()]
        )
        .unwrap(),
        "https://notes.example/n/42"
    );

    sess_a
        .schedule_reminder(LocalReminder {
            id: "r1".into(),
            channel_id: "default".into(),
            title: "Follow up".into(),
            body: "Open note 42".into(),
            trigger: LocalTrigger::AfterDelayMs {
                delay_ms: 60_000,
                repeats: false,
            },
            tap_url: Some("https://notes.example/n/42".into()),
            data: json!({"noteId": 42}),
        })
        .unwrap();
    sess_b
        .schedule_reminder(LocalReminder {
            id: "r1".into(),
            channel_id: "default".into(),
            title: "Other session".into(),
            body: String::new(),
            trigger: LocalTrigger::Immediate,
            tap_url: Some("exact-notes://notes.example/inbox".into()),
            data: Json::Null,
        })
        .unwrap();

    let routed = sess_a.deliver_tap("r1", "default", true, None).unwrap();
    assert_eq!(routed.as_deref(), Some("https://notes.example/n/42"));
    assert_eq!(sess_a.drain_actions().len(), 1);
    assert!(sess_b.routed_taps().is_empty());

    // Destroy Session A: Session A refuses new calls while Session B keeps running.
    sess_a.destroy();
    assert!(sess_a.is_destroyed());
    assert_eq!(
        sess_a.deliver_tap("r1", "default", true, None),
        Err(NotificationError::Destroyed)
    );
    assert_eq!(sess_b.scheduled_ids(), vec!["r1".to_string()]);
    assert_eq!(
        sess_b.deliver_tap("r1", "default", true, None).unwrap(),
        Some("exact-notes://notes.example/inbox".into())
    );
    sess_b.destroy();
}

/// W1 check: every hostile tap URL is refused at scheduling time.
fn refuses_hostile_tap_urls(
    mut schedule: impl FnMut(crate::native::LocalReminder) -> Result<(), NotificationError>,
) -> Result<(), String> {
    let bad_urls = [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "https://attacker.example/steal",
        "https://notes.example/notes/../admin",
        "https://user:pass@notes.example/n/1",
        "https://notes.example/a b",
        "https://notes.example\\@evil.example/",
        "not-a-url",
    ];
    for bad in bad_urls {
        let accepted = schedule(crate::native::LocalReminder {
            id: "bad".into(),
            channel_id: "default".into(),
            title: "Bad".into(),
            body: String::new(),
            trigger: LocalTrigger::Immediate,
            tap_url: Some(bad.into()),
            data: Json::Null,
        });
        if accepted.is_ok() {
            return Err(format!("hostile tap URL `{bad}` was accepted"));
        }
    }
    Ok(())
}

#[test]
fn seeded_tap_url_bypass_and_malformed_urls_are_refused() {
    use crate::native::NativeNotificationsHost;

    let mut host = NativeNotificationsHost::new(
        7,
        1,
        vec!["https".into(), "exact-notes".into()],
        vec!["notes.example".into()],
    );
    assert_eq!(
        refuses_hostile_tap_urls(|r| host.schedule_reminder(r)),
        Ok(())
    );

    // Seeded double: schedules straight into the core, skipping tap URL validation.
    let mut core = NotificationCenterCore::default();
    let seeded = refuses_hostile_tap_urls(|r| {
        core.schedule_local(LocalNotification {
            id: r.id,
            channel_id: r.channel_id,
            title: r.title,
            body: r.body,
            trigger: r.trigger,
            attachment_uri: None,
            data: r.data,
        })
    });
    assert_eq!(
        seeded,
        Err("hostile tap URL `javascript:alert(1)` was accepted".into())
    );
}

#[test]
fn queued_calls_resume_once_cancel_cleanly_and_push_is_refused_in_real_host() {
    use crate::native::{DoorCallOutcome, NativeNotificationsHost};
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{
        Binding, CallOrigin, DoorError, DoorTraceEvent, ModuleDoor, PermissionState, SessionGrants,
    };

    let mut grants = SessionGrants::default();
    grants.allow_capability("notifications.deliver");
    grants.allow_capability("notifications.push");
    let mut door = ModuleDoor::new(3, 1, Target::Ios, vec![schema()], grants, false).unwrap();
    door.bind_package(
        PACKAGE_ID,
        "default",
        Binding::Real,
        BTreeSet::from(["local".into(), "push".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    let mut coords = HostCoordinatorRegistry::default();
    let mut host = NativeNotificationsHost::new(3, 1, vec!["https".into()], vec![]);
    let args =
        |id: &str| BTreeMap::from([("id".into(), json!(id)), ("title".into(), json!("Queued"))]);

    // Hold the notification-center coordinator so the next two calls queue.
    let (held, _) = door
        .admit_call(
            &mut coords,
            PACKAGE_ID,
            "scheduleLocal",
            &args("holder"),
            1,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )
        .unwrap();
    let mut queue = |id: &str| match host
        .call_through_door(
            &mut door,
            &mut coords,
            "scheduleLocal",
            args(id),
            1,
            CallOrigin::App,
        )
        .unwrap()
    {
        DoorCallOutcome::Queued { request_id, .. } => request_id,
        other => panic!("expected Queued, got {other:?}"),
    };
    let runs = queue("runs");
    let cancelled = queue("cancelled");
    assert!(host.scheduled_ids().is_empty());
    assert_eq!(
        host.cancel_queued(&mut door, &mut coords, cancelled),
        Some(vec![])
    );
    assert_eq!(host.cancel_queued(&mut door, &mut coords, cancelled), None);
    assert_eq!(door.leases.queued_len(), 1);

    let woken = door
        .deliver_reply(&mut coords, held.request_id, &Ok(Json::Null))
        .unwrap();
    assert!(host.drain_woken(&mut door, &mut coords, woken).is_empty());
    assert_eq!(door.leases.queued_len(), 0);
    assert_eq!(host.take_resumed(), vec![(runs, Ok(Json::Null))]);
    assert!(host.take_resumed().is_empty());
    assert_eq!(host.scheduled_ids(), vec!["runs".to_string()]);
    let completed = |id: u64| {
        door.trace()
            .iter()
            .filter(|e| matches!(e, DoorTraceEvent::CallCompleted { request_id, .. } if *request_id == id))
            .count()
    };
    assert_eq!(completed(runs), 1);
    assert_eq!(completed(cancelled), 0);
    assert!(door.trace().contains(&DoorTraceEvent::CallCancelled {
        request_id: cancelled
    }));

    // The push slice is deferred to 1.0 GA: the Real host refuses it loudly.
    for op in ["subscribePush", "unsubscribePush"] {
        let refused = host.call_through_door(
            &mut door,
            &mut coords,
            op,
            BTreeMap::new(),
            1,
            CallOrigin::App,
        );
        assert!(
            matches!(&refused, Err(DoorError::Custom { code, message })
                if code == "DeferredToGa" && message.contains("1.0 GA")),
            "{op}: {refused:?}"
        );
    }
    assert!(host.destroy_through_door(&mut door, &mut coords).is_empty());
    assert!(host.is_destroyed());
}

#[test]
fn a_waiter_cancelled_or_destroyed_after_its_lease_is_granted_frees_the_lease() {
    use crate::native::{DoorCallOutcome, NativeNotificationsHost};
    use exact_module_door::lease::{Admission, HostCoordinatorRegistry};
    use exact_module_door::{Binding, CallOrigin, ModuleDoor, PermissionState, SessionGrants};

    let mut grants = SessionGrants::default();
    grants.allow_capability("notifications.deliver");
    let mut door = ModuleDoor::new(3, 1, Target::Ios, vec![schema()], grants, false).unwrap();
    door.bind_package(
        PACKAGE_ID,
        "default",
        Binding::Real,
        BTreeSet::from(["local".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    let mut coords = HostCoordinatorRegistry::default();
    let mut host = NativeNotificationsHost::new(3, 1, vec!["https".into()], vec![]);
    let args =
        |id: &str| BTreeMap::from([("id".into(), json!(id)), ("title".into(), json!("Queued"))]);
    let admit = |door: &mut ModuleDoor, coords: &mut HostCoordinatorRegistry, id: &str| {
        let (ctx, adm) = door
            .admit_call(
                coords,
                PACKAGE_ID,
                "scheduleLocal",
                &args(id),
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
    };
    let queue = |host: &mut NativeNotificationsHost,
                 door: &mut ModuleDoor,
                 coords: &mut HostCoordinatorRegistry,
                 id: &str| {
        match host
            .call_through_door(door, coords, "scheduleLocal", args(id), 1, CallOrigin::App)
            .unwrap()
        {
            DoorCallOutcome::Queued { request_id, .. } => request_id,
            other => panic!("expected Queued, got {other:?}"),
        }
    };

    // The holder settles, granting its lease to the waiter, and the waiter is cancelled
    // before the woken list is drained. The successor that release wakes runs once.
    let (holder, _) = admit(&mut door, &mut coords, "holder");
    let waiter = queue(&mut host, &mut door, &mut coords, "cancelled");
    let successor = queue(&mut host, &mut door, &mut coords, "successor");
    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(Json::Null))
        .unwrap();
    assert_eq!(woken.iter().map(|w| w.0).collect::<Vec<_>>(), vec![waiter]);
    assert_eq!(
        host.cancel_queued(&mut door, &mut coords, waiter),
        Some(vec![])
    );
    assert!(host.drain_woken(&mut door, &mut coords, woken).is_empty());
    assert_eq!(host.take_resumed(), vec![(successor, Ok(Json::Null))]);
    assert_eq!(host.scheduled_ids(), vec!["successor".to_string()]);
    let (third, adm) = admit(&mut door, &mut coords, "third");
    assert!(matches!(adm, Admission::Acquired(_)), "{adm:?}");
    door.deliver_reply(&mut coords, third, &Ok(Json::Null))
        .unwrap();

    // Destroying the host between the holder's settlement and the drain frees it too.
    let (holder, _) = admit(&mut door, &mut coords, "holder-2");
    queue(&mut host, &mut door, &mut coords, "destroyed");
    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(Json::Null))
        .unwrap();
    assert_eq!(woken.len(), 1);
    assert!(host.destroy_through_door(&mut door, &mut coords).is_empty());
    assert!(host.drain_woken(&mut door, &mut coords, woken).is_empty());
    assert!(host.take_resumed().is_empty());

    let (after, adm) = admit(&mut door, &mut coords, "after-destroy");
    assert!(matches!(adm, Admission::Acquired(_)), "{adm:?}");
    door.deliver_reply(&mut coords, after, &Ok(Json::Null))
        .unwrap();
    // A successor queued by another host on the same door: the host that cancels the
    // granted waiter, or is destroyed holding it, returns that wake instead of dropping
    // it, and the other host runs the successor.
    let ids = |woken: &[(u64, exact_module_door::lease::LeaseId)]| {
        woken.iter().map(|w| w.0).collect::<Vec<_>>()
    };
    let mut first = NativeNotificationsHost::new(3, 1, vec!["https".into()], vec![]);
    let mut second = NativeNotificationsHost::new(4, 1, vec!["https".into()], vec![]);
    let (holder, _) = admit(&mut door, &mut coords, "holder-3");
    let waiter = queue(&mut first, &mut door, &mut coords, "cancelled-3");
    let successor = queue(&mut second, &mut door, &mut coords, "successor-3");
    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(Json::Null))
        .unwrap();
    assert_eq!(ids(&woken), vec![waiter]);
    let elsewhere = first.cancel_queued(&mut door, &mut coords, waiter).unwrap();
    assert_eq!(ids(&elsewhere), vec![successor]);
    assert!(first.drain_woken(&mut door, &mut coords, woken).is_empty());
    assert!(first.take_resumed().is_empty());
    assert!(second
        .drain_woken(&mut door, &mut coords, elsewhere)
        .is_empty());
    assert_eq!(second.take_resumed(), vec![(successor, Ok(Json::Null))]);
    let (third, adm) = admit(&mut door, &mut coords, "third-3");
    assert!(matches!(adm, Admission::Acquired(_)), "{adm:?}");
    door.deliver_reply(&mut coords, third, &Ok(Json::Null))
        .unwrap();

    let (holder, _) = admit(&mut door, &mut coords, "holder-4");
    queue(&mut first, &mut door, &mut coords, "destroyed-4");
    let successor = queue(&mut second, &mut door, &mut coords, "successor-4");
    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(Json::Null))
        .unwrap();
    let elsewhere = first.destroy_through_door(&mut door, &mut coords);
    assert_eq!(ids(&elsewhere), vec![successor]);
    assert!(first.drain_woken(&mut door, &mut coords, woken).is_empty());
    assert!(second
        .drain_woken(&mut door, &mut coords, elsewhere)
        .is_empty());
    assert_eq!(second.take_resumed(), vec![(successor, Ok(Json::Null))]);
    let (_, adm) = admit(&mut door, &mut coords, "after-destroy-4");
    assert!(matches!(adm, Admission::Acquired(_)), "{adm:?}");
}

#[test]
fn e7_hostless_digests_codegen_conformance_and_declared_only_honesty_for_local_slice() {
    use exact_module_receipts::{
        verify_b1_promotion, HourlyModuleEvidence, QualificationKey, RequiredSliceCell,
        SliceQualificationStatus, SliceReceipt,
    };
    use exact_module_schema::codegen::{generate_kotlin, generate_swift6, generate_typescript_dts};
    use exact_module_schema::digest::{
        sha256_hex as schema_sha256, target_impl_digest, target_schema_digest, TargetImplInputs,
    };
    use exact_module_schema::support::HostSupportTable;

    let s = schema();
    let table = HostSupportTable::generate(&[&s]).unwrap();
    let swift_stub = generate_swift6(&s, "local", "ExactModules").unwrap();
    let kotlin_stub = generate_kotlin(&s, "local").unwrap();
    let web_dts = generate_typescript_dts(&s);

    let swift_src = include_str!("../swift/ExactNotifications.swift");
    let kotlin_src = include_str!("../android/ExactNotifications.kt");
    let web_src = include_str!("../web/notifications.mjs");
    assert!(swift_stub.content.contains("ExactNotificationsLocalSlice"));
    assert!(swift_src.contains("ExactNotificationsLocalSlice"));
    assert!(kotlin_stub.content.contains("ExactNotificationsLocalSlice"));
    assert!(kotlin_src.contains("ExactNotificationsLocalSlice"));
    assert!(web_src.contains("export function implementation"));

    let cargo_lock = std::fs::read(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../Cargo.lock"),
    )
    .unwrap();
    let rust_core = BTreeMap::from([
        ("src/lib.rs".into(), include_bytes!("lib.rs").to_vec()),
        ("src/native.rs".into(), include_bytes!("native.rs").to_vec()),
    ]);

    let make_inputs = |adapter_path: &str,
                       adapter_bytes: &[u8],
                       gen_path: &str,
                       gen_bytes: &[u8],
                       tuple: &str,
                       lock_bytes: &[u8]| TargetImplInputs {
        impl_files: BTreeMap::from([(adapter_path.into(), adapter_bytes.to_vec())]),
        rust_core_files: rust_core.clone(),
        generated_bindings: BTreeMap::from([(gen_path.into(), gen_bytes.to_vec())]),
        vendor_lockfiles: BTreeMap::from([("Cargo.lock".into(), lock_bytes.to_vec())]),
        compiler_sdk_tuple: tuple.into(),
    };

    let targets = [
        (
            Target::Ios,
            make_inputs(
                "swift/ExactNotifications.swift",
                swift_src.as_bytes(),
                &swift_stub.relative_path,
                swift_stub.content.as_bytes(),
                "swift-6-ios17",
                &cargo_lock,
            ),
        ),
        (
            Target::Android,
            make_inputs(
                "android/ExactNotifications.kt",
                kotlin_src.as_bytes(),
                &kotlin_stub.relative_path,
                kotlin_stub.content.as_bytes(),
                "kotlin-2-api34",
                &cargo_lock,
            ),
        ),
        (
            Target::Web,
            make_inputs(
                "web/notifications.mjs",
                web_src.as_bytes(),
                &web_dts.relative_path,
                web_dts.content.as_bytes(),
                "web-esm",
                &cargo_lock,
            ),
        ),
    ];

    // The library manifest the `local` slice declares is part of its Android implementation.
    let mut targets = targets;
    let (manifest_path, manifest_xml) = declared_manifest_fragment(&s);
    assert_eq!(targets[1].0, Target::Android);
    targets[1]
        .1
        .impl_files
        .insert(manifest_path.into(), manifest_xml.as_bytes().to_vec());
    let mut manifest_dropped = targets[1].1.clone();
    manifest_dropped.impl_files.remove(manifest_path);
    assert_ne!(
        target_impl_digest(&targets[1].1),
        target_impl_digest(&manifest_dropped)
    );

    let mut required = Vec::new();
    for (target, inputs) in &targets {
        let d1 = target_impl_digest(inputs);
        let d2 = target_impl_digest(inputs);
        assert_eq!(d1, d2);
        assert_eq!(d1.len(), 64);

        let mut mutated_lock = inputs.clone();
        mutated_lock
            .vendor_lockfiles
            .insert("Cargo.lock".into(), b"mutated-lock".to_vec());
        assert_ne!(d1, target_impl_digest(&mutated_lock));

        let schema_digest = target_schema_digest(&s, "default", "local", *target).unwrap();
        assert_eq!(schema_digest.len(), 64);

        required.push(RequiredSliceCell {
            package_id: PACKAGE_ID.into(),
            provider: "default".into(),
            slice: "local".into(),
            target: *target,
            expected_impl_digest: d1,
        });
    }

    // Without external baked-release receipts, every supported cell MUST remain DeclaredOnly.
    let empty_evidence = HourlyModuleEvidence {
        commit: "hostless-unit".into(),
        record_sha256: schema_sha256(b"hostless-unit"),
        single_signer_verified: true,
        unattended_receipts: vec![],
        verified_attestations: vec![],
    };
    let verdict = verify_b1_promotion(&table, &required, &empty_evidence);
    assert!(!verdict.admit_head_advance);
    for target in [Target::Ios, Target::Android, Target::Web] {
        let key = format!("{PACKAGE_ID}:default:local:{}", target.as_str());
        assert!(
            matches!(
                verdict.statuses.get(&key),
                Some(SliceQualificationStatus::DeclaredOnly { .. })
            ),
            "expected DeclaredOnly for {key}: {:?}",
            verdict.statuses.get(&key)
        );
    }

    // A hostless receipt with `baked_release_driven_externally: false` MUST also be refused.
    let ios_schema = target_schema_digest(&s, "default", "local", Target::Ios).unwrap();
    let hostless_receipt = SliceReceipt {
        package_id: PACKAGE_ID.into(),
        key: QualificationKey {
            target_schema_digest: ios_schema,
            target_impl_digest: required[0].expected_impl_digest.clone(),
            provider: "default".into(),
            capability_slice: "local".into(),
            target: Target::Ios,
            os_version: "hostless".into(),
            suite_version: "1".into(),
            receipt_class: ReceiptClass::Unattended,
        },
        passed: true,
        baked_release_driven_externally: false,
        destroy_verified: true,
        two_session_isolated: true,
        trace_parity_passed: true,
    };
    assert!(!hostless_receipt.satisfies_bar());
    let hostless_evidence = HourlyModuleEvidence {
        commit: "hostless-unit".into(),
        record_sha256: schema_sha256(b"hostless-unit"),
        single_signer_verified: true,
        unattended_receipts: vec![hostless_receipt],
        verified_attestations: vec![],
    };
    let hostless_verdict = verify_b1_promotion(&table, &required[..1], &hostless_evidence);
    assert!(!hostless_verdict.admit_head_advance);
    assert!(matches!(
        hostless_verdict
            .statuses
            .get("@exact/notifications:default:local:ios"),
        Some(SliceQualificationStatus::DeclaredOnly { .. })
    ));
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "hourly: compiles ExactNotifications.swift with swiftc"]
fn swift_adapter_typechecks_against_generated_stub() {
    use exact_module_schema::codegen::generate_swift6;
    let s = schema();
    let swift_stub = generate_swift6(&s, "local", "ExactModules").unwrap();
    typecheck_swift6_against_generated_stub(
        &swift_stub.content,
        "swift/ExactNotifications.swift",
        "notifications-local",
    );
}

#[cfg(target_os = "macos")]
fn typecheck_swift6_against_generated_stub(stub_src: &str, adapter_rel: &str, tag: &str) {
    use std::path::PathBuf;
    use std::process::Command;

    let sdk_out = Command::new("xcrun")
        .args(["--sdk", "iphonesimulator", "--show-sdk-path"])
        .output()
        .expect("xcrun is required on macOS to typecheck the Swift 6 adapter; install Xcode");
    assert!(
        sdk_out.status.success(),
        "xcrun found no iphonesimulator SDK; install Xcode with the iOS Simulator SDK:\n{}",
        String::from_utf8_lossy(&sdk_out.stderr)
    );
    let sdk = String::from_utf8_lossy(&sdk_out.stdout).trim().to_string();
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let runtime_swift = manifest_dir
        .join("../../apple-runtime/ExactModules.swift")
        .canonicalize()
        .unwrap();
    let adapter_swift = manifest_dir.join(adapter_rel).canonicalize().unwrap();

    let tmp = std::env::temp_dir().join(format!("exact-swift6-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    let mod_path = tmp.join("ExactModules.swiftmodule");
    let build_rt = Command::new("swiftc")
        .args([
            "-swift-version",
            "6",
            "-warnings-as-errors",
            "-enable-library-evolution",
            "-parse-as-library",
            "-emit-module",
            "-emit-module-path",
            mod_path.to_str().unwrap(),
            "-module-name",
            "ExactModules",
            "-sdk",
            &sdk,
            "-target",
            "arm64-apple-ios17.0-simulator",
            runtime_swift.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        build_rt.status.success(),
        "ExactModules build failed:\n{}",
        String::from_utf8_lossy(&build_rt.stderr)
    );

    let stub_path = tmp.join("GeneratedSlice.swift");
    std::fs::write(&stub_path, stub_src).unwrap();
    let check = Command::new("swiftc")
        .args([
            "-typecheck",
            "-swift-version",
            "6",
            "-warnings-as-errors",
            "-parse-as-library",
            "-sdk",
            &sdk,
            "-target",
            "arm64-apple-ios17.0-simulator",
            "-I",
            tmp.to_str().unwrap(),
            stub_path.to_str().unwrap(),
            adapter_swift.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(
        check.status.success(),
        "Swift 6 typecheck failed for {adapter_rel}:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );
}

/// The text from `signature` to the first line closing it at `indent`.
fn body_of<'a>(src: &'a str, signature: &str, indent: &str) -> &'a str {
    let start = src
        .find(signature)
        .unwrap_or_else(|| panic!("missing `{signature}`"));
    let close = format!("\n{indent}}}\n");
    let len = src[start..]
        .find(&close)
        .unwrap_or_else(|| panic!("unclosed `{signature}`"));
    &src[start..start + len + close.len()]
}

fn position(body: &str, needle: &str) -> usize {
    body.find(needle)
        .unwrap_or_else(|| panic!("missing `{needle}` in:\n{body}"))
}

/// The Android manifest fragment the `local` slice declares: its path and contents.
fn declared_manifest_fragment(s: &ModuleSchema) -> (&str, &str) {
    let fragments: Vec<_> = s
        .slice("local")
        .unwrap()
        .contributions
        .iter()
        .filter_map(|c| match c {
            BundleContribution::AndroidManifestFragment { path, xml } => {
                Some((path.as_str(), xml.as_str()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(fragments.len(), 1, "{fragments:?}");
    fragments[0]
}

/// The `<receiver>` element naming `class_name` in `manifest`'s application element.
fn receiver_in<'a>(manifest: &'a str, class_name: &str) -> Option<&'a str> {
    let open = manifest.find("<application")?;
    let close = open + manifest[open..].find("</application>")?;
    let application = &manifest[open..close];
    let name = application.find(&format!(r#"android:name="{class_name}""#))?;
    let start = application[..name].rfind("<receiver")?;
    let end = start + application[start..].find("/>")?;
    Some(&application[start..end])
}

#[test]
fn local_slice_ships_its_receiver_manifest_into_the_assembled_app_manifest() {
    use exact_module_schema::android::assemble_android_manifest;
    use exact_module_schema::export::export_declaration_json;

    let s = schema();
    let (path, xml) = declared_manifest_fragment(&s);
    assert_eq!(path, ANDROID_MANIFEST_PATH);
    assert_eq!(xml, include_str!("../android/AndroidManifest.xml"));
    let declaration: Json = serde_json::from_str(&export_declaration_json(&s).unwrap()).unwrap();
    assert_eq!(
        declaration["slices"]["local"]["androidManifestFragments"],
        json!([ANDROID_MANIFEST_PATH])
    );
    assert!(declaration["slices"]["push"]
        .get("androidManifestFragments")
        .is_none());

    // An Android app reaching `scheduleLocal` links `local`; its manifest, assembled from
    // the closure's contributions, registers the receiver unexported.
    let plan = AppModulePlan {
        app_id: "app.example".into(),
        target: Target::Android,
        profile: DistributionProfile::AppStore,
        embed_mode: EmbedMode::Standalone,
        selected_providers: BTreeMap::new(),
        config_values: BTreeMap::new(),
        acknowledged_privileged: BTreeSet::new(),
        artifacts: vec![ArtifactPlan {
            kind: ArtifactKind::MainExecutable,
            id: "main".into(),
            reached_symbols: vec![SymbolRef::Operation {
                package_id: PACKAGE_ID.into(),
                name: "scheduleLocal".into(),
            }],
            link_ahead_slices: vec![],
            opted_in_activation_roots: vec![],
        }],
    };
    let closure = solve_closure(&[&s], &plan).unwrap();
    let base = r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="app.example">
    <application android:label="App">
        <activity android:name=".MainActivity" android:exported="true" />
    </application>
</manifest>
"#;
    let assembled = assemble_android_manifest(base, &closure.contributions).unwrap();
    let class_name = "exact.modules.exact_notifications.ExactNotificationDeliveryReceiver";
    let receiver = receiver_in(&assembled, class_name).unwrap_or_else(|| panic!("{assembled}"));
    assert!(
        receiver.contains(r#"android:exported="false""#),
        "{receiver}"
    );
    assert!(assembled
        .contains(r#"<uses-permission android:name="android.permission.POST_NOTIFICATIONS" />"#));
    assert!(assembled.contains(r#"<activity android:name=".MainActivity""#));

    // Seeded: a `local` slice that ships no fragment assembles a manifest without the receiver.
    let mut seeded = schema();
    let local = seeded
        .slices
        .iter_mut()
        .find(|s| s.name == "local")
        .unwrap();
    local
        .contributions
        .retain(|c| !matches!(c, BundleContribution::AndroidManifestFragment { .. }));
    let closure = solve_closure(&[&seeded], &plan).unwrap();
    let assembled = assemble_android_manifest(base, &closure.contributions).unwrap();
    assert_eq!(receiver_in(&assembled, class_name), None);
}

#[test]
fn android_manifest_declares_the_kotlin_delivery_receiver_unexported() {
    let manifest = include_str!("../android/AndroidManifest.xml");
    let kotlin = include_str!("../android/ExactNotifications.kt");
    let package = kotlin
        .lines()
        .find_map(|l| l.strip_prefix("package "))
        .expect("Kotlin package line")
        .trim();
    assert!(kotlin.contains("class ExactNotificationDeliveryReceiver : BroadcastReceiver()"));
    let class_name = format!("{package}.ExactNotificationDeliveryReceiver");

    assert!(manifest
        .contains(r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android">"#));
    let open = position(manifest, "<application>");
    let application = &manifest[open..open + position(&manifest[open..], "</application>")];
    let start = position(application, "<receiver");
    let end = start + position(&application[start..], "/>");
    let receiver = &application[start..end];
    assert!(
        receiver.contains(&format!(r#"android:name="{class_name}""#)),
        "{receiver}"
    );
    assert!(
        receiver.contains(r#"android:exported="false""#),
        "{receiver}"
    );
    assert_eq!(manifest.matches("<receiver").count(), 1);
}

#[test]
fn android_destroy_cancels_every_posted_tag_and_fences_in_flight_alarms() {
    let kotlin = include_str!("../android/ExactNotifications.kt");

    // destroy() sweeps visible notifications for every recorded post and fenced tag, after the
    // fence is cleared and including tags an earlier process left fenced or posted.
    let destroy = body_of(kotlin, "    fun destroy() {", "    ");
    let monitor = position(destroy, "synchronized(prefs) {");
    let fence = position(
        destroy,
        "prefs.edit().apply { fenced.forEach { remove(it) } }.commit()",
    );
    let shown = position(
        destroy,
        "posted.edit().apply {\n                    shown.forEach { remove(it) }\n                    remove(counterKey)\n                }.commit()",
    );
    let sweep = position(
        destroy,
        "for (tag in fenced + shown + groupKey(sessionId, generation))",
    );
    assert!(destroy.contains("it.startsWith(sessionPrefix)"));
    assert!(monitor < fence && fence < shown && shown < sweep);
    assert!(sweep < position(destroy, "alarmManager.cancel(pending)"));

    // Each alarm carries a fresh token stored before the alarm is set.
    let schedule = body_of(
        kotlin,
        "    fun scheduleLocal(reminder: ExactLocalReminder) {",
        "    ",
    );
    let stored = position(
        schedule,
        "liveAlarms(context).edit().putString(tag, token).commit()",
    );
    assert!(stored < position(schedule, r#"putExtra("exact.token", token)"#));
    assert!(stored < position(schedule, "alarmManager.setAndAllowWhileIdle"));

    // cancelLocal clears the token and sweeps the visible notification under the fence's monitor.
    let cancel = body_of(kotlin, "    fun cancelLocal(id: String) {", "    ");
    let monitor = position(cancel, "synchronized(fence) {");
    let cleared = position(cancel, "fence.edit().remove(tag).commit()");
    assert!(monitor < cleared && cleared < position(cancel, "notifications.cancel(tag"));

    // The receiver's final token check and its post hold the same monitor, so a cancel or
    // destroy() that returned has either swept the post or fenced it out. The behaviour is
    // run under Robolectric by `ExactNotificationsDeliveryFenceTest`.
    let receive = body_of(kotlin, "    override fun onReceive(", "    ");
    let monitor = position(receive, "synchronized(fence) {");
    let check = monitor
        + position(
            &receive[monitor..],
            "if (fence.getString(tag, null) != token) return",
        );
    let notify = position(
        receive,
        "postGrouped(\n                context, tag, notification, sessionId, generation, channelId, tapActivity, javaClass,",
    );
    assert!(monitor < check && check < notify);
    assert!(kotlin.contains("getSharedPreferences(LIVE_ALARMS_PREFS, Context.MODE_PRIVATE)"));
}

#[test]
fn ios_router_join_leave_and_delegate_install_run_on_the_main_actor() {
    let swift = include_str!("../swift/ExactNotifications.swift");
    let attach = body_of(swift, "  @MainActor\n  static func attach(", "  ");
    let detach = body_of(swift, "  @MainActor\n  func detach(_ proxy:", "  ");
    assert!(attach.contains("center.delegate as? ExactNotificationsCenterRouter"));
    assert!(attach.contains("center.delegate = router"));
    assert!(detach.contains("center.delegate = prior"));

    // No other code reads or writes the center's delegate.
    let touches = swift.matches("center.delegate").count();
    assert_eq!(
        touches,
        attach.matches("center.delegate").count() + detach.matches("center.delegate").count()
    );

    // The session joins in its main-actor initializer, before it is returned, and leaves on
    // the main actor. Delivery right after initialization is run on macOS by
    // `ios_tap_reaches_a_session_delivered_right_after_initialization`.
    let init = body_of(swift, "  @MainActor\n  public init(", "  ");
    assert!(init.contains("self.router = ExactNotificationsCenterRouter.attach(proxy, to: center)"));
    assert!(!swift.contains("Task { @MainActor in\n        ExactNotificationsCenterRouter.attach"));
    let destroy = body_of(
        swift,
        "  public func destroy() -> Task<Void, Never> {",
        "  ",
    );
    let leave = position(destroy, "return Task { @MainActor in");
    assert!(leave < position(destroy, "joined.detach(proxy, from: targetCenter)"));
    assert!(position(destroy, "proxy?.detach()") < leave);
    assert!(swift.contains("await destroy().value"));
}

#[test]
fn regression_tap_url_encoded_traversal_ipv6_ports_and_fifo_wake_order() {
    use crate::native::{validate_tap_url, DoorCallOutcome, NativeNotificationsHost};
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{Binding, CallOrigin, ModuleDoor, PermissionState, SessionGrants};

    let schemes = vec!["https".into()];
    let hosts = vec!["notes.example".into(), "[::1]".into()];

    for bad in [
        "https://notes.example/notes/%2e%2e/admin",
        "https://notes.example/notes/%2E%2E/admin",
        "https://notes.example/notes/%2e/admin",
        "https://notes.example/./admin",
        "https://notes.example:notaport/ok",
        "https://[::1/bad",
        "https://[::1]:notaport/ok",
    ] {
        assert!(
            matches!(
                validate_tap_url(bad, &schemes, &hosts),
                Err(NotificationError::InvalidTapUrl(_))
            ),
            "must reject hostile/malformed URL: {bad}"
        );
    }
    assert!(validate_tap_url("https://[::1]:8443/notes/1", &schemes, &hosts).is_ok());
    assert!(validate_tap_url("https://[::1]/notes/1", &schemes, &hosts).is_ok());

    // FIFO wake order in drain_woken: two waiters woken in order [w1, w2] must run w1 then w2.
    let mut grants = SessionGrants::default();
    grants.allow_capability("notifications.deliver");
    let mut door = ModuleDoor::new(9, 1, Target::Ios, vec![schema()], grants, false).unwrap();
    door.bind_package(
        PACKAGE_ID,
        "default",
        Binding::Real,
        BTreeSet::from(["local".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    let mut coords = HostCoordinatorRegistry::default();
    let mut host = NativeNotificationsHost::new(9, 1, schemes, vec![]);
    let args = |id: &str| BTreeMap::from([("id".into(), json!(id)), ("title".into(), json!(id))]);
    let (h, _) = door
        .admit_call(
            &mut coords,
            PACKAGE_ID,
            "scheduleLocal",
            &args("hold"),
            1,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )
        .unwrap();
    let DoorCallOutcome::Queued { request_id: w1, .. } = host
        .call_through_door(
            &mut door,
            &mut coords,
            "scheduleLocal",
            args("first"),
            2,
            CallOrigin::App,
        )
        .unwrap()
    else {
        panic!("expected queued w1");
    };
    let DoorCallOutcome::Queued { request_id: w2, .. } = host
        .call_through_door(
            &mut door,
            &mut coords,
            "scheduleLocal",
            args("second"),
            3,
            CallOrigin::App,
        )
        .unwrap()
    else {
        panic!("expected queued w2");
    };
    let woken = door
        .deliver_reply(&mut coords, h.request_id, &Ok(Json::Null))
        .unwrap();
    let _ = host.drain_woken(&mut door, &mut coords, woken);
    let order: Vec<u64> = host.take_resumed().into_iter().map(|(id, _)| id).collect();
    assert_eq!(order, vec![w1, w2]);
}
