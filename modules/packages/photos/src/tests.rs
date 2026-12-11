use super::*;
use exact_module_schema::closure::{
    solve_closure, AppModulePlan, ArtifactKind, ArtifactPlan, EmbedMode, SymbolRef,
};
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn picker_only_needs_zero_library_grants_and_valid_mediastore_uris_pass() {
    let s = schema();
    s.validate().unwrap();

    let plan = AppModulePlan {
        app_id: "app.gallery".into(),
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
                name: "pickMedia".into(),
            }],
            link_ahead_slices: vec![],
            opted_in_activation_roots: vec![],
        }],
    };
    let resolved = solve_closure(&[&s], &plan).unwrap();
    assert!(resolved.grants.is_empty());
    assert!(resolved.contributions.is_empty());

    assert_eq!(
        validate_android_media_uri("content://media/external/images/media/42"),
        Ok(MediaKind::Image)
    );
    assert_eq!(
        validate_android_media_uri("content://media/external/video/media/99"),
        Ok(MediaKind::Video)
    );
    assert_eq!(
        validate_android_media_uri(
            "content://media/picker/0/com.android.providers.media.photopicker/media/100001"
        ),
        Ok(MediaKind::Image)
    );

    let mut sess = PhotosSession::default();
    sess.begin_load(1, Some("content://media/external/images/media/42"))
        .unwrap();
    assert_eq!(sess.in_flight_count(), 1);
    assert!(sess.cancel_load(1));
    sess.destroy();
    assert_eq!(sess.begin_load(2, None), Err(PhotosError::Destroyed));
}

#[test]
fn seeded_refuses_arbitrary_content_authorities_traversal_and_file_uris() {
    for bad in [
        "content://com.android.contacts/contacts/1",
        "content://settings/secure/android_id",
        "content://media/external/images/media/../secret",
        "content://media/external/images/media/42?projection=*",
        "content://media/picker/notdigits/com.android.providers.media.photopicker/media/42",
        "content://media/picker/0/com.android.providers.media.photopicker/evil/42",
        "content://media/picker/0/com.android.providers.media.photopicker/%2e%2e/42",
        "content://media/picker/0/com.android.providers.media.photopicker/media/extra/42",
        "file:///data/data/com.example/databases/app.db",
    ] {
        assert!(
            matches!(
                validate_android_media_uri(bad),
                Err(PhotosError::UnsafeMediaUri(_))
            ),
            "must refuse unsafe URI {bad}"
        );
    }
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "exact3-photos-{tag}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn native_photos_trace_parity_mime_size_caps_temp_cleanup_and_two_session_isolation() {
    use crate::native::{DoorCallOutcome, NativePhotosHost, PickPolicy};
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{
        Binding, CallOrigin, DoorError, ModuleDoor, PermissionState, SessionGrants,
    };
    use exact_module_doubles::{compare_door_traces, L0Interpreter, L1SessionHost};
    use serde_json::Value as Json;

    // L0 schema evaluation agrees with array result for pickMedia.
    let l0 = L0Interpreter::new(schema());
    assert!(matches!(
        l0.evaluate_operation("pickMedia").unwrap(),
        exact_module_doubles::L0Outcome::Value(Json::Array(_))
    ));

    let root = temp_dir("native");
    let grants = SessionGrants::default(); // picker slice needs zero grants!

    let mut door_l1 =
        ModuleDoor::new(1, 1, Target::Ios, vec![schema()], grants.clone(), false).unwrap();
    door_l1
        .bind_package(
            PACKAGE_ID,
            "default",
            Binding::Double,
            BTreeSet::from(["picker".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
    let mut coords_l1 = HostCoordinatorRegistry::default();
    let mut host_l1 = L1SessionHost::new(PACKAGE_ID, "default", Binding::Double, PhotosReducer);

    let mut door_real = ModuleDoor::new(2, 1, Target::Ios, vec![schema()], grants, false).unwrap();
    door_real
        .bind_package(
            PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["picker".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
    let mut coords_real = HostCoordinatorRegistry::default();
    let mut host_real = NativePhotosHost::new(
        2,
        1,
        &root,
        PickPolicy {
            max_count: 2,
            max_bytes_per_item: 1024,
            allow_images: true,
            allow_videos: true,
        },
    );

    // Stage one valid image attachment and verify foreground/activation gate + trace parity.
    let staged = host_real
        .stage_picked_bytes(
            1,
            "asset-1",
            "image/png",
            b"fake-png-bytes",
            Some("content://media/picker/0/com.android.providers.media.photopicker/media/100"),
        )
        .unwrap();
    assert!(staged.staged_path.exists());
    assert_eq!(staged.kind, MediaKind::Image);

    // Missing user activation must be refused by the door before reaching host.
    let no_act = host_real
        .call_through_door(
            &mut door_real,
            &mut coords_real,
            "pickMedia",
            BTreeMap::new(),
            1,
            CallOrigin::App,
            false,
            true,
        )
        .unwrap_err();
    assert!(matches!(no_act, DoorError::UserActivationRequired { .. }));

    // Fresh real door for clean trace parity comparison against L1 double.
    let mut door_real2 = ModuleDoor::new(
        3,
        1,
        Target::Ios,
        vec![schema()],
        SessionGrants::default(),
        false,
    )
    .unwrap();
    door_real2
        .bind_package(
            PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["picker".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
    let mut coords_real2 = HostCoordinatorRegistry::default();

    host_l1
        .call(
            &mut door_l1,
            &mut coords_l1,
            "pickMedia",
            BTreeMap::new(),
            1,
            CallOrigin::UserGesture,
            true,
            true,
            None,
        )
        .unwrap();
    let real_out = host_real
        .call_through_door(
            &mut door_real2,
            &mut coords_real2,
            "pickMedia",
            BTreeMap::new(),
            1,
            CallOrigin::UserGesture,
            true,
            true,
        )
        .unwrap();
    assert_eq!(
        real_out,
        DoorCallOutcome::Settled(json!([{ "id": "asset-1", "kind": "image" }]), vec![])
    );
    compare_door_traces(door_l1.trace(), door_real2.trace()).unwrap();

    // Oversize & over-limit & unsafe asset id refused.
    assert!(matches!(
        host_real.stage_picked_bytes(2, "big", "image/jpeg", &[0u8; 2048], None),
        Err(PhotosError::FileTooLarge {
            bytes: 2048,
            limit: 1024
        })
    ));
    assert!(matches!(
        host_real.stage_picked_bytes(3, "../escape", "image/jpeg", b"ok", None),
        Err(PhotosError::InvalidAssetId(_))
    ));
    let _second = host_real
        .stage_picked_bytes(4, "clip-2", "video/mp4", b"video-bytes", None)
        .unwrap();
    assert!(matches!(
        host_real.stage_picked_bytes(5, "third", "image/webp", b"nope", None),
        Err(PhotosError::SelectionLimitExceeded { count: 3, limit: 2 })
    ));

    // Two-session isolation: destroying host_real deletes only host_real's staged temp files.
    let mut sess_b = NativePhotosHost::new(20, 1, &root, PickPolicy::default());
    let b_item = sess_b
        .stage_picked_bytes(1, "asset-b", "image/jpeg", b"session-b-jpg", None)
        .unwrap();
    assert!(b_item.staged_path.exists());

    host_real.destroy();
    assert!(host_real.is_destroyed());
    assert!(!staged.staged_path.exists());
    assert!(!host_real.staging_dir().exists());
    assert_eq!(
        host_real.stage_picked_bytes(6, "after", "image/png", b"no", None),
        Err(PhotosError::Destroyed)
    );
    assert!(b_item.staged_path.exists());

    sess_b.destroy();
    assert!(!b_item.staged_path.exists());
    let _ = std::fs::remove_dir_all(&root);
}

/// W1 check: a stager refuses active or disallowed MIME types. `stage` is called with
/// `(asset_id, mime, bytes)`.
fn refuses_disallowed_mimes(
    mut stage: impl FnMut(&str, &str, &[u8]) -> Result<(), PhotosError>,
) -> Result<(), &'static str> {
    for bad_mime in ["image/svg+xml", "text/html", "application/javascript"] {
        if stage("svg-1", bad_mime, b"<svg/>").is_ok() {
            return Err("active/disallowed MIME type was accepted");
        }
    }
    Ok(())
}

#[test]
fn seeded_disallowed_mime_bypass_is_refused() {
    use crate::native::{NativePhotosHost, PickPolicy};

    let root = temp_dir("seeded-mime");
    let mut host = NativePhotosHost::new(1, 1, &root, PickPolicy::default());
    let real = refuses_disallowed_mimes(|id, mime, bytes| {
        host.stage_picked_bytes(1, id, mime, bytes, None)
            .map(|_| ())
    });
    host.destroy();
    assert_eq!(real, Ok(()));

    // Seeded double: stages without MIME validation, as a bypassed host would.
    let mut staged = Vec::new();
    let seeded = refuses_disallowed_mimes(|id, _mime, bytes| {
        staged.push((id.to_string(), bytes.len()));
        Ok(())
    });
    assert_eq!(seeded, Err("active/disallowed MIME type was accepted"));
    let _ = std::fs::remove_dir_all(&root);
}

/// The text of `src` from the first `start` up to the next `end` after it.
fn section<'a>(src: &'a str, start: &str, end: &str) -> &'a str {
    let Some(from) = src.find(start) else {
        return "";
    };
    let rest = &src[from..];
    let stop = rest[start.len()..]
        .find(end)
        .map_or(rest.len(), |i| i + start.len());
    &rest[..stop]
}

/// W1 check on the iOS adapter: each controller reports to a delegate bound to its own pick,
/// cancellation retires only the pick of its request ID, and a retired pick's callback is ignored.
fn swift_picks_are_bound_to_their_request(src: &str) -> Result<(), &'static str> {
    if src.contains("pendingCompletion") || src.contains("picker.delegate = self") {
        return Err("controllers report to a session-wide completion");
    }
    if !src.contains("final class PickerDelegate: NSObject, PHPickerViewControllerDelegate")
        || !src.contains("picker.delegate = delegate")
    {
        return Err("controllers have no per-pick delegate");
    }
    let cancel = section(src, "func cancelPendingPick", "func retire");
    if !cancel.contains("pick.requestId == requestId") || !cancel.contains("claimLocked(pick)") {
        return Err("cancellation ignores its request ID");
    }
    let claim = section(src, "func claimLocked", "\n  }\n");
    if !claim.contains("guard active === pick else { return nil }") {
        return Err("a retired pick can still be claimed");
    }
    let finish = section(src, "func finishPicking", "group.enter()");
    if !finish.contains("guard state.lock.withLock({ state.active === pick }) else { return }") {
        return Err("a retired pick's callback is not ignored");
    }
    Ok(())
}

/// W1 check on the Android adapter: a pick stays registered while its files stage, and exactly
/// one of completion, cancellation and `destroy()` claims it before results or deletions.
fn kotlin_staging_stays_claimable(src: &str) -> Result<(), &'static str> {
    if src.contains("pendingCallback") {
        return Err("a session-wide callback slot remains");
    }
    let handle = section(src, "private fun handlePickedUris", "private fun finish");
    if handle.contains(" = null") || handle.contains("claimLocked") {
        return Err("the pick is unregistered before its files stage");
    }
    let finish = section(src, "private fun finish", "private fun stageBatch");
    let locked = section(
        finish,
        "synchronized(stateMonitor)",
        "for (file in orphans)",
    );
    if !locked.contains("claimLocked(pick.id) === pick") || !locked.contains("stagedFiles.addAll") {
        return Err("completion publishes without claiming in the same critical section");
    }
    if !finish.contains("if (!won) return\n        try {\n            pick.callback(result)") {
        return Err("a lost claim still settles the callback");
    }
    if !locked.contains("delivery = publishing") || !finish.contains("delivered.done.countDown()") {
        return Err("a won success is delivered without fencing destroy()");
    }
    let stage = section(src, "private fun stageBatch", "private fun copyBounded");
    if stage.contains("stagedFiles.add") || !stage.contains("check(pending === pick)") {
        return Err("staging hands files to the session before the claim");
    }
    let destroy = section(src, "fun destroy() {", "private data class Quad");
    if !destroy.contains("destroyClaimed = pending?.let { claimLocked(it.id) }")
        || !destroy.contains("val p = destroyClaimed ?: pending?.let { claimLocked(it.id) }")
        || !destroy.contains("p?.batch")
    {
        return Err("destroy() does not claim the staging pick and delete its batch");
    }
    let deliver = section(src, "private fun finish(", "private fun stageBatch");
    if !destroy.contains("teardownDeferred = true\n                return\n")
        || !deliver.contains("if (deferred) tearDown()")
    {
        return Err("destroy() inside a delivery deletes the files it is reading");
    }
    let wait = destroy.find("inFlight?.done?.await()");
    let delete = destroy.find("file.delete()");
    if wait.is_none() || delete.is_none() || wait >= delete {
        return Err("destroy() deletes files before an in-flight success is delivered");
    }
    Ok(())
}

#[test]
fn seeded_late_picker_callbacks_and_destroy_during_staging_are_refused() {
    let swift = include_str!("../swift/ExactPhotos.swift");
    assert_eq!(swift_picks_are_bound_to_their_request(swift), Ok(()));
    for (from, to, why) in [
        (
            "picker.delegate = delegate",
            "picker.delegate = self",
            "controllers report to a session-wide completion",
        ),
        (
            "pick.requestId == requestId",
            "pick.requestId == pick.requestId",
            "cancellation ignores its request ID",
        ),
        (
            "guard active === pick else { return nil }",
            "",
            "a retired pick can still be claimed",
        ),
        (
            "guard state.lock.withLock({ state.active === pick }) else { return }",
            "",
            "a retired pick's callback is not ignored",
        ),
    ] {
        assert!(swift.contains(from), "seed anchor missing: {from}");
        let seeded = swift.replacen(from, to, 1);
        assert_eq!(swift_picks_are_bound_to_their_request(&seeded), Err(why));
    }

    let kotlin = include_str!("../android/ExactPhotos.kt");
    assert_eq!(kotlin_staging_stays_claimable(kotlin), Ok(()));
    for (from, to, why) in [
        (
            "synchronized(stateMonitor) { pending }",
            "synchronized(stateMonitor) { pending.also { pending = null } }",
            "the pick is unregistered before its files stage",
        ),
        (
            "claimLocked(pick.id) === pick",
            "pending == null",
            "completion publishes without claiming in the same critical section",
        ),
        (
            "if (!won) return\n        try {",
            "try {",
            "a lost claim still settles the callback",
        ),
        (
            "delivery = publishing\n",
            "\n",
            "a won success is delivered without fencing destroy()",
        ),
        (
            "inFlight?.done?.await()\n",
            "\n",
            "destroy() deletes files before an in-flight success is delivered",
        ),
        (
            "batch.add(file)",
            "batch.add(file)\n                    stagedFiles.add(file)",
            "staging hands files to the session before the claim",
        ),
        (
            "destroyClaimed = pending?.let { claimLocked(it.id) }",
            "destroyClaimed = pending",
            "destroy() does not claim the staging pick and delete its batch",
        ),
        (
            "teardownDeferred = true\n                return\n",
            "return tearDown()\n",
            "destroy() inside a delivery deletes the files it is reading",
        ),
    ] {
        assert!(kotlin.contains(from), "seed anchor missing: {from}");
        let seeded = kotlin.replacen(from, to, 1);
        assert_eq!(kotlin_staging_stays_claimable(&seeded), Err(why));
    }
}

#[test]
fn queued_pick_runs_once_when_holder_settles_and_cancelled_pick_never_runs() {
    use crate::native::{DoorCallOutcome, NativePhotosHost, PickPolicy};
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{
        Binding, CallOrigin, DoorTraceEvent, ModuleDoor, PermissionState, SessionGrants,
    };

    // Queue contention on the picker sheet so a second pick waits for the first.
    let mut queued_schema = schema();
    queued_schema.operations[0].contention = ContentionPolicy::Queue;
    let root = temp_dir("queued");
    let mut door = ModuleDoor::new(
        7,
        1,
        Target::Ios,
        vec![queued_schema],
        SessionGrants::default(),
        false,
    )
    .unwrap();
    door.bind_package(
        PACKAGE_ID,
        "default",
        Binding::Real,
        BTreeSet::from(["picker".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    let mut coords = HostCoordinatorRegistry::default();
    let mut host = NativePhotosHost::new(7, 1, &root, PickPolicy::default());
    host.stage_picked_bytes(1, "asset-1", "image/png", b"png", None)
        .unwrap();

    let hold = |door: &mut ModuleDoor, coords: &mut HostCoordinatorRegistry| {
        door.admit_call(
            coords,
            PACKAGE_ID,
            "pickMedia",
            &BTreeMap::new(),
            1,
            CallOrigin::UserGesture,
            true,
            true,
            false,
            None,
            None,
        )
        .unwrap()
        .0
        .request_id
    };
    let pick = |host: &mut NativePhotosHost,
                door: &mut ModuleDoor,
                coords: &mut HostCoordinatorRegistry| {
        match host
            .call_through_door(
                door,
                coords,
                "pickMedia",
                BTreeMap::new(),
                1,
                CallOrigin::UserGesture,
                true,
                true,
            )
            .unwrap()
        {
            DoorCallOutcome::Queued { request_id, .. } => request_id,
            other => panic!("expected a queued pick, got {other:?}"),
        }
    };
    let completed = |door: &ModuleDoor, id: u64| {
        door.trace()
            .iter()
            .filter(|e| matches!(e, DoorTraceEvent::CallCompleted { request_id, .. } if *request_id == id))
            .count()
    };

    // A queued pick runs exactly once when the holder settles.
    let holder = hold(&mut door, &mut coords);
    let waiter = pick(&mut host, &mut door, &mut coords);
    assert!(host.take_resumed().is_empty());
    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(json!([])))
        .unwrap();
    assert!(host.drain_woken(&mut door, &mut coords, woken).is_empty());
    let resumed = host.take_resumed();
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0].0, waiter);
    assert_eq!(
        resumed[0].1.as_ref().unwrap(),
        &json!([{ "id": "asset-1", "kind": "image" }])
    );
    assert_eq!(completed(&door, waiter), 1);

    // A cancelled pick never runs and leaves no waiter behind.
    let holder = hold(&mut door, &mut coords);
    let waiter = pick(&mut host, &mut door, &mut coords);
    assert_eq!(
        host.cancel_queued(&mut door, &mut coords, waiter),
        Some(vec![])
    );
    assert_eq!(host.cancel_queued(&mut door, &mut coords, waiter), None);
    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(json!([])))
        .unwrap();
    assert!(woken.is_empty());
    assert!(host.drain_woken(&mut door, &mut coords, woken).is_empty());
    assert!(host.take_resumed().is_empty());
    assert_eq!(completed(&door, waiter), 0);

    // destroy_through_door withdraws a still-queued pick, so the sheet frees cleanly.
    let holder = hold(&mut door, &mut coords);
    let waiter = pick(&mut host, &mut door, &mut coords);
    assert!(host.destroy_through_door(&mut door, &mut coords).is_empty());
    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(json!([])))
        .unwrap();
    assert!(woken.iter().all(|(id, _)| *id != waiter));
    assert!(host.is_destroyed());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_waiter_cancelled_or_destroyed_after_its_lease_is_granted_frees_the_lease() {
    use crate::native::{DoorCallOutcome, NativePhotosHost, PickPolicy};
    use exact_module_door::lease::{Admission, HostCoordinatorRegistry};
    use exact_module_door::{Binding, CallOrigin, ModuleDoor, PermissionState, SessionGrants};

    let mut queued_schema = schema();
    queued_schema.operations[0].contention = ContentionPolicy::Queue;
    let root = temp_dir("granted-cancel");
    let mut door = ModuleDoor::new(
        8,
        1,
        Target::Ios,
        vec![queued_schema],
        SessionGrants::default(),
        false,
    )
    .unwrap();
    door.bind_package(
        PACKAGE_ID,
        "default",
        Binding::Real,
        BTreeSet::from(["picker".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    let mut coords = HostCoordinatorRegistry::default();
    let mut host = NativePhotosHost::new(8, 1, &root, PickPolicy::default());
    let admit = |door: &mut ModuleDoor, coords: &mut HostCoordinatorRegistry| {
        let (ctx, adm) = door
            .admit_call(
                coords,
                PACKAGE_ID,
                "pickMedia",
                &BTreeMap::new(),
                1,
                CallOrigin::UserGesture,
                true,
                true,
                false,
                None,
                None,
            )
            .unwrap();
        (ctx.request_id, adm)
    };
    let pick = |host: &mut NativePhotosHost,
                door: &mut ModuleDoor,
                coords: &mut HostCoordinatorRegistry| {
        match host
            .call_through_door(
                door,
                coords,
                "pickMedia",
                BTreeMap::new(),
                1,
                CallOrigin::UserGesture,
                true,
                true,
            )
            .unwrap()
        {
            DoorCallOutcome::Queued { request_id, .. } => request_id,
            other => panic!("expected a queued pick, got {other:?}"),
        }
    };

    // The holder settles, granting its lease to the waiter, and the waiter is cancelled
    // before the woken list is drained. The successor that release wakes runs once.
    let (holder, _) = admit(&mut door, &mut coords);
    let waiter = pick(&mut host, &mut door, &mut coords);
    let successor = pick(&mut host, &mut door, &mut coords);
    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(json!([])))
        .unwrap();
    assert_eq!(woken.iter().map(|w| w.0).collect::<Vec<_>>(), vec![waiter]);
    assert_eq!(
        host.cancel_queued(&mut door, &mut coords, waiter),
        Some(vec![])
    );
    assert!(host.drain_woken(&mut door, &mut coords, woken).is_empty());
    assert_eq!(host.take_resumed(), vec![(successor, Ok(json!([])))]);
    let (third, adm) = admit(&mut door, &mut coords);
    assert!(matches!(adm, Admission::Acquired(_)), "{adm:?}");
    door.deliver_reply(&mut coords, third, &Ok(json!([])))
        .unwrap();

    // Destroying the host between the holder's settlement and the drain frees it too.
    let (holder, _) = admit(&mut door, &mut coords);
    pick(&mut host, &mut door, &mut coords);
    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(json!([])))
        .unwrap();
    assert_eq!(woken.len(), 1);
    assert!(host.destroy_through_door(&mut door, &mut coords).is_empty());
    assert!(host.drain_woken(&mut door, &mut coords, woken).is_empty());
    assert!(host.take_resumed().is_empty());

    let (after, adm) = admit(&mut door, &mut coords);
    assert!(matches!(adm, Admission::Acquired(_)), "{adm:?}");
    door.deliver_reply(&mut coords, after, &Ok(json!([])))
        .unwrap();
    // A successor queued by another host on the same door: the host that cancels the
    // granted waiter, or is destroyed holding it, returns that wake instead of dropping
    // it, and the other host runs the successor.
    let ids = |woken: &[(u64, exact_module_door::lease::LeaseId)]| {
        woken.iter().map(|w| w.0).collect::<Vec<_>>()
    };
    let mut first = NativePhotosHost::new(8, 1, root.join("a"), PickPolicy::default());
    let mut second = NativePhotosHost::new(9, 1, root.join("b"), PickPolicy::default());
    let (holder, _) = admit(&mut door, &mut coords);
    let waiter = pick(&mut first, &mut door, &mut coords);
    let successor = pick(&mut second, &mut door, &mut coords);
    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(json!([])))
        .unwrap();
    assert_eq!(ids(&woken), vec![waiter]);
    let elsewhere = first.cancel_queued(&mut door, &mut coords, waiter).unwrap();
    assert_eq!(ids(&elsewhere), vec![successor]);
    assert!(first.drain_woken(&mut door, &mut coords, woken).is_empty());
    assert!(first.take_resumed().is_empty());
    assert!(second
        .drain_woken(&mut door, &mut coords, elsewhere)
        .is_empty());
    assert_eq!(second.take_resumed(), vec![(successor, Ok(json!([])))]);
    let (third, adm) = admit(&mut door, &mut coords);
    assert!(matches!(adm, Admission::Acquired(_)), "{adm:?}");
    door.deliver_reply(&mut coords, third, &Ok(json!([])))
        .unwrap();

    let (holder, _) = admit(&mut door, &mut coords);
    pick(&mut first, &mut door, &mut coords);
    let successor = pick(&mut second, &mut door, &mut coords);
    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(json!([])))
        .unwrap();
    let elsewhere = first.destroy_through_door(&mut door, &mut coords);
    assert_eq!(ids(&elsewhere), vec![successor]);
    assert!(first.drain_woken(&mut door, &mut coords, woken).is_empty());
    assert!(second
        .drain_woken(&mut door, &mut coords, elsewhere)
        .is_empty());
    assert_eq!(second.take_resumed(), vec![(successor, Ok(json!([])))]);
    let (_, adm) = admit(&mut door, &mut coords);
    assert!(matches!(adm, Admission::Acquired(_)), "{adm:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn e7_hostless_digests_codegen_conformance_and_declared_only_honesty_for_photos_picker() {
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

    let swift_stub = generate_swift6(&s, "picker", "ExactModules").unwrap();
    let kotlin_stub = generate_kotlin(&s, "picker").unwrap();
    let web_dts = generate_typescript_dts(&s);

    let swift_src = include_str!("../swift/ExactPhotos.swift");
    let kotlin_src = include_str!("../android/ExactPhotos.kt");
    let web_src = include_str!("../web/photos.mjs");
    assert!(swift_stub.content.contains("ExactPhotosPickerSlice"));
    assert!(swift_src.contains("ExactPhotosPickerSlice"));
    assert!(kotlin_stub.content.contains("ExactPhotosPickerSlice"));
    assert!(kotlin_src.contains("ExactPhotosPickerSlice"));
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
                       tuple: &str| TargetImplInputs {
        impl_files: BTreeMap::from([(adapter_path.into(), adapter_bytes.to_vec())]),
        rust_core_files: rust_core.clone(),
        generated_bindings: BTreeMap::from([(gen_path.into(), gen_bytes.to_vec())]),
        vendor_lockfiles: BTreeMap::from([("Cargo.lock".into(), cargo_lock.to_vec())]),
        compiler_sdk_tuple: tuple.into(),
    };

    let targets = [
        (
            Target::Ios,
            make_inputs(
                "swift/ExactPhotos.swift",
                swift_src.as_bytes(),
                &swift_stub.relative_path,
                swift_stub.content.as_bytes(),
                "swift-6-ios17",
            ),
        ),
        (
            Target::Android,
            make_inputs(
                "android/ExactPhotos.kt",
                kotlin_src.as_bytes(),
                &kotlin_stub.relative_path,
                kotlin_stub.content.as_bytes(),
                "kotlin-2-api34",
            ),
        ),
        (
            Target::Web,
            make_inputs(
                "web/photos.mjs",
                web_src.as_bytes(),
                &web_dts.relative_path,
                web_dts.content.as_bytes(),
                "web-esm",
            ),
        ),
    ];

    let mut required = Vec::new();
    for (target, inputs) in &targets {
        let digest = target_impl_digest(inputs);
        assert_eq!(digest, target_impl_digest(inputs));
        assert_eq!(digest.len(), 64);
        let mut mutated = inputs.clone();
        mutated
            .vendor_lockfiles
            .insert("Cargo.lock".into(), b"mutated".to_vec());
        assert_ne!(digest, target_impl_digest(&mutated));
        let schema_digest = target_schema_digest(&s, "default", "picker", *target).unwrap();
        assert_eq!(schema_digest.len(), 64);

        required.push(RequiredSliceCell {
            package_id: PACKAGE_ID.into(),
            provider: "default".into(),
            slice: "picker".into(),
            target: *target,
            expected_impl_digest: digest,
        });
    }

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
        let key = format!("{PACKAGE_ID}:default:picker:{}", target.as_str());
        assert!(matches!(
            verdict.statuses.get(&key),
            Some(SliceQualificationStatus::DeclaredOnly { .. })
        ));
    }

    let web_schema = target_schema_digest(&s, "default", "picker", Target::Web).unwrap();
    let hostless_receipt = SliceReceipt {
        package_id: PACKAGE_ID.into(),
        key: QualificationKey {
            target_schema_digest: web_schema,
            target_impl_digest: required[2].expected_impl_digest.clone(),
            provider: "default".into(),
            capability_slice: "picker".into(),
            target: Target::Web,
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

    #[cfg(target_os = "macos")]
    typecheck_swift6_against_generated_stub(
        &swift_stub.content,
        "swift/ExactPhotos.swift",
        "photos-picker",
    );
}

#[cfg(target_os = "macos")]
fn typecheck_swift6_against_generated_stub(stub_src: &str, adapter_rel: &str, tag: &str) {
    use std::path::PathBuf;
    use std::process::Command;

    let sdk_out = Command::new("xcrun")
        .args(["--sdk", "iphonesimulator", "--show-sdk-path"])
        .output()
        .expect("Swift 6 typecheck needs `xcrun` on macOS; install the Xcode command line tools");
    assert!(
        sdk_out.status.success(),
        "Swift 6 typecheck needs the iphonesimulator SDK; `xcrun --show-sdk-path` failed:\n{}",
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
