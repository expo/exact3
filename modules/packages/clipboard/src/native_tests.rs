use crate::native::{ClipboardEdge, ClipboardNativeHost, HostReply, RealClipboardEdge};
use crate::tests::make_chunk;
use crate::*;
use exact_module_door::lease::{Admission, HostCoordinatorRegistry};
use exact_module_door::{
    Binding, CallOrigin, DoorError, ModuleDoor, PermissionState, SessionGrants,
};
use exact_module_doubles::{compare_door_traces, L0Interpreter, L1SessionHost};
use exact_module_schema::predicates::{PredicateOp, PredicateTerm, ResponsePredicate};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn make_door(session_id: u64, target: Target, binding: Binding, granted: bool) -> ModuleDoor {
    let mut grants = SessionGrants::default();
    if granted {
        grants.capabilities.insert("clipboard.read".into());
        grants.capabilities.insert("clipboard.write".into());
    }
    let mut door = ModuleDoor::new(session_id, 1, target, vec![schema()], grants, false).unwrap();
    door.bind_package(
        PACKAGE_ID,
        "default",
        binding,
        BTreeSet::from(["core".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    door
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("exact-clip-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn png(marker: &[u8]) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend(make_chunk(b"IHDR", &[0u8; 13]));
    png.extend(make_chunk(b"eXIf", b"PRIVATE"));
    png.extend(make_chunk(b"IDAT", marker));
    png.extend(make_chunk(b"IEND", b""));
    png
}

fn done(reply: Result<HostReply, DoorError>) -> Json {
    match reply.unwrap() {
        HostReply::Done(value) => value,
        other => panic!("expected a reply, got {other:?}"),
    }
}

#[test]
fn native_host_matches_l0_and_l1_traces_on_the_canonical_scenario() {
    let l0 = L0Interpreter::new(schema());
    for op in ["readText", "writeText", "writeHtml", "writePng"] {
        assert!(l0.evaluate_operation(op).is_ok(), "{op}");
    }
    let mut coords_d = HostCoordinatorRegistry::default();
    let mut door_d = make_door(1, Target::Ios, Binding::Double, true);
    let mut l1 = L1SessionHost::new(PACKAGE_ID, "default", Binding::Double, ClipboardReducer);
    let calls = [
        ("writeText", json!({"text": "hello exact"}), false),
        ("readText", json!({}), true),
        (
            "writeHtml",
            json!({"html": "<p onclick=\"x()\">Safe<script>evil()</script></p>"}),
            false,
        ),
    ];
    for (op, args, activation) in calls {
        let args: BTreeMap<String, Json> = serde_json::from_value(args).unwrap();
        let origin = if activation {
            CallOrigin::UserGesture
        } else {
            CallOrigin::App
        };
        l1.call(
            &mut door_d,
            &mut coords_d,
            op,
            args,
            1,
            origin,
            activation,
            true,
            None,
        )
        .unwrap();
    }
    door_d.destroy(&mut coords_d);

    let mut coords_r = HostCoordinatorRegistry::default();
    let mut door_r = make_door(2, Target::Ios, Binding::Real, true);
    let mut native = ClipboardNativeHost::new_real(scratch("canonical"));
    let (text, html) = native
        .run_canonical_scenario(&mut door_r, &mut coords_r)
        .unwrap();
    assert_eq!(text, json!({ "text": "hello exact" }));
    assert_eq!(html, json!("<p>Safe</p>"));
    assert!(native.is_destroyed());
    compare_door_traces(door_d.trace(), door_r.trace()).unwrap();
}

#[test]
fn native_reads_only_the_current_clipboard_item() {
    let dir = scratch("replacement");
    let mut host = ClipboardNativeHost::new_real(dir.clone());
    let mut door = make_door(1, Target::Ios, Binding::Real, true);
    let mut coords = HostCoordinatorRegistry::default();
    done(host.write_text(&mut door, &mut coords, 1, true, "first"));
    done(host.write_html(&mut door, &mut coords, 1, true, "<b>Fish &amp; chips</b>"));
    assert_eq!(
        done(host.read_text(&mut door, &mut coords, 1, true, true)),
        json!({"text": "Fish & chips"})
    );
    done(host.write_text(&mut door, &mut coords, 1, true, "second"));
    assert_eq!(host.edge().last_html(), None);
    assert!(host
        .write_sanitized_png_spill(&mut door, &mut coords, 1, true, &b"bad"[..], 100)
        .is_err());
    assert_eq!(host.edge().read_text().as_deref(), Some("second"));
    done(host.write_sanitized_png_spill(&mut door, &mut coords, 1, true, png(b"x"), 100));
    assert_eq!(
        done(host.read_text(&mut door, &mut coords, 1, true, true)),
        json!({"text": null})
    );
    assert_eq!(host.destroy(&mut door, &mut coords), 1);
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn write_png_runs_through_the_door_and_spills_a_sanitized_file() {
    let dir = scratch("png-door");
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = make_door(3, Target::Android, Binding::Real, true);
    let mut host = ClipboardNativeHost::new_real(dir.clone());
    let first = png(b"one");
    assert_eq!(
        done(host.write_sanitized_png_spill(
            &mut door,
            &mut coords,
            1,
            true,
            first.as_slice(),
            100
        )),
        Json::Null
    );
    done(host.write_sanitized_png_spill(&mut door, &mut coords, 1, true, png(b"two"), 500));
    let spills = host.edge().spill_paths();
    assert_eq!(spills.len(), 2);
    let written = std::fs::read(&spills[0]).unwrap();
    assert_eq!(written, sanitize_png(&first).unwrap());
    assert!(!written.windows(7).any(|w| w == b"PRIVATE"));
    assert_eq!(host.sweep_expired_spills(200), 1);
    assert_eq!(host.edge().spill_paths().len(), 1);
    let calls = door
        .trace()
        .iter()
        .filter(|e| format!("{e:?}").contains("writePng"));
    assert_eq!(calls.count(), 4, "two admissions and two completions");

    // An invalid image is refused with its own error, and leaves the spills as they were.
    let mut bad = png(b"three");
    bad.drain(8..33);
    let refused =
        host.write_sanitized_png_spill(&mut door, &mut coords, 1, true, bad.as_slice(), 900);
    assert_eq!(
        refused,
        Err(DoorError::Custom {
            code: "INVALID_PNG".into(),
            message: "MISSING_IHDR".into()
        })
    );
    assert_eq!(host.edge().spill_paths().len(), 1);
    assert_eq!(host.destroy(&mut door, &mut coords), 1);
    assert!(spills.iter().all(|p| !p.exists()));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn write_png_is_refused_without_grant_foreground_or_session_and_on_spill_failure() {
    let dir = scratch("png-refusals");
    let image = png(b"x");
    let mut coords = HostCoordinatorRegistry::default();
    let mut ungranted = make_door(4, Target::Ios, Binding::Real, false);
    let mut host = ClipboardNativeHost::new_real(dir.clone());
    assert!(matches!(
        host.write_sanitized_png_spill(&mut ungranted, &mut coords, 1, true, image.as_slice(), 9),
        Err(DoorError::GrantDenied { .. })
    ));
    let mut door = make_door(5, Target::Ios, Binding::Real, true);
    assert!(matches!(
        host.write_sanitized_png_spill(&mut door, &mut coords, 1, false, image.as_slice(), 9),
        Err(DoorError::ForegroundRequired { .. })
    ));
    assert!(host.edge().spill_paths().is_empty() && !dir.exists());

    // A spill directory that cannot be made fails as a spill, not as a malformed image.
    std::fs::write(&dir, b"a file where the directory goes").unwrap();
    let failed =
        host.write_sanitized_png_spill(&mut door, &mut coords, 1, true, image.as_slice(), 9);
    assert!(
        matches!(&failed, Err(DoorError::Custom { code, .. }) if code == "SPILL_FAILED"),
        "{failed:?}"
    );
    std::fs::remove_file(&dir).unwrap();

    host.destroy(&mut door, &mut coords);
    assert!(matches!(
        host.write_sanitized_png_spill(&mut door, &mut coords, 1, true, image.as_slice(), 9),
        Err(DoorError::SessionDestroyed { session_id: 5 })
    ));
    assert!(!dir.exists());
}

#[test]
fn oversized_reads_and_writes_are_refused_and_change_nothing() {
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = make_door(6, Target::Ios, Binding::Real, true);
    let mut host = ClipboardNativeHost::new_real(scratch("caps"));
    done(host.write_text(&mut door, &mut coords, 1, true, "0123456789"));
    host.max_bytes = 8;
    let read = host.read_text(&mut door, &mut coords, 1, true, true);
    assert!(matches!(&read, Err(DoorError::Custom { code, .. }) if code == "PAYLOAD_TOO_LARGE"));
    hold_pasteboard(&mut door, &mut coords);
    let trace = door.trace().len();
    let over = "ééééx";
    for write in [
        host.write_text(&mut door, &mut coords, 1, true, over),
        host.write_html(&mut door, &mut coords, 1, true, over),
    ] {
        assert!(
            matches!(&write, Err(DoorError::Custom { code, .. }) if code == "PAYLOAD_TOO_LARGE"),
            "{write:?}"
        );
    }
    let image = host.write_sanitized_png_spill(&mut door, &mut coords, 1, true, png(b"p"), 9);
    assert!(matches!(&image, Err(DoorError::Custom { code, .. }) if code == "PAYLOAD_TOO_LARGE"));
    assert_eq!(door.trace().len(), trace);
    assert_eq!(host.pending_count(), 0);
    assert!(matches!(
        host.write_text(&mut door, &mut coords, 1, true, "éééé"),
        Ok(HostReply::Pending { .. })
    ));
    assert_eq!(host.edge().read_text().as_deref(), Some("0123456789"));
    assert!(host.edge().spill_paths().is_empty());
    host.destroy(&mut door, &mut coords);
}

/// A door that refuses every `writePng` reply (a response predicate no reply meets).
fn refuse_every_png_reply(door: &mut ModuleDoor) {
    door.register_response_predicates(
        PACKAGE_ID,
        vec![ResponsePredicate {
            name: "seeded-refusal".into(),
            operation: "writePng".into(),
            lhs: PredicateTerm::IntLit { value: 0 },
            op: PredicateOp::Eq,
            rhs: PredicateTerm::IntLit { value: 1 },
            admission: true,
        }],
    );
}

/// The check: a `writePng` whose reply the door refuses keeps no spill, tracked or on
/// disk, and frees the pasteboard lease.
fn refused_png_keeps_no_spill(name: &str, seed_keep: bool) -> Result<(), String> {
    let dir = scratch(name);
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = make_door(7, Target::Ios, Binding::Real, true);
    refuse_every_png_reply(&mut door);
    let mut host = ClipboardNativeHost::new_real(dir.clone());
    host.seed_keep_refused_spill = seed_keep;
    done(host.write_text(&mut door, &mut coords, 1, true, "previous"));
    let reply = host.write_sanitized_png_spill(&mut door, &mut coords, 1, true, png(b"r"), 9);
    let mut problems = Vec::new();
    if !matches!(reply, Err(DoorError::ProtocolViolation { .. })) {
        problems.push(format!("the door's refusal was not returned: {reply:?}"));
    }
    if host.edge().read_text().as_deref() != Some("previous") {
        problems.push("the refused image replaced the current clipboard item".into());
    }
    let tracked = host.edge().spill_paths().len();
    let on_disk = std::fs::read_dir(&dir).map_or(0, |entries| entries.count());
    if tracked != 0 || on_disk != 0 {
        problems.push(format!("{tracked} spill(s) tracked, {on_disk} on disk"));
    }
    if !next_call_acquires(&mut door, &mut coords) {
        problems.push("the pasteboard lease is still held".into());
    }
    host.destroy(&mut door, &mut coords);
    let _ = std::fs::remove_dir_all(&dir);
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("; "))
    }
}

#[test]
fn a_png_reply_the_door_refuses_keeps_no_spill() {
    refused_png_keeps_no_spill("png-refused", false).unwrap();
}

/// Seed: a host that keeps the spill it wrote when the door refuses the reply.
#[test]
fn seeded_spill_kept_after_a_refused_reply_is_refused() {
    let err = refused_png_keeps_no_spill("png-refused-seed", true).unwrap_err();
    assert_eq!(err, "1 spill(s) tracked, 1 on disk");
}

/// Admits a call on the pasteboard directly, as a call another party holds open.
fn hold_pasteboard(door: &mut ModuleDoor, coords: &mut HostCoordinatorRegistry) -> u64 {
    let args = BTreeMap::from([("text".into(), json!("holder"))]);
    let (ctx, admission) = door
        .admit_call(
            coords,
            PACKAGE_ID,
            "writeText",
            &args,
            9,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )
        .unwrap();
    assert!(matches!(admission, Admission::Acquired(_)));
    ctx.request_id
}

/// Whether a fresh call on the pasteboard is granted its lease at once.
fn next_call_acquires(door: &mut ModuleDoor, coords: &mut HostCoordinatorRegistry) -> bool {
    let (ctx, admission) = door
        .admit_call(
            coords,
            PACKAGE_ID,
            "readText",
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
    let acquired = matches!(admission, Admission::Acquired(_));
    if acquired {
        door.deliver_reply(coords, ctx.request_id, &Ok(json!({"text": null})))
            .unwrap();
    }
    acquired
}

#[test]
fn queued_calls_wait_for_the_lease_and_run_when_woken() {
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = make_door(7, Target::Ios, Binding::Real, true);
    let mut host = ClipboardNativeHost::new_real(scratch("queued"));
    let holder = hold_pasteboard(&mut door, &mut coords);

    let first = host.write_text(&mut door, &mut coords, 1, true, "queued");
    let second = host.write_html(&mut door, &mut coords, 1, true, "<b onclick=x>b</b>");
    let (Ok(HostReply::Pending { request_id: a }), Ok(HostReply::Pending { request_id: b })) =
        (first, second)
    else {
        panic!("calls behind a held lease must stay pending");
    };
    assert_eq!(host.pending_count(), 2);
    assert_eq!(
        host.edge().read_text(),
        None,
        "nothing runs before its lease"
    );

    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(Json::Null))
        .unwrap();
    assert_eq!(woken.iter().map(|w| w.0).collect::<Vec<_>>(), vec![a]);
    let results = host.resume(&mut door, &mut coords, woken);
    assert_eq!(
        results,
        vec![(a, Ok(Json::Null)), (b, Ok(json!("<b>b</b>")))],
        "the first completion wakes the second"
    );
    assert_eq!(host.edge().read_text().as_deref(), Some("b"));
    assert_eq!(host.edge().last_html(), Some("<b>b</b>"));
    assert_eq!(host.pending_count(), 0);
    assert!(
        next_call_acquires(&mut door, &mut coords),
        "no lease leaked"
    );
    host.destroy(&mut door, &mut coords);
}

#[test]
fn seeded_early_replies_leave_the_clipboard_write_queued_until_granted() {
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = make_door(8, Target::Ios, Binding::Real, true);
    let mut host = ClipboardNativeHost::new_real(scratch("queued-seed"));
    let holder = hold_pasteboard(&mut door, &mut coords);
    let Ok(HostReply::Pending { request_id }) =
        host.write_text(&mut door, &mut coords, 1, true, "ready")
    else {
        panic!("expected a pending call");
    };
    let trace = door.trace().len();
    for reply in [Ok(Json::Null), Err("failed".into())] {
        assert_eq!(
            door.deliver_reply(&mut coords, request_id, &reply),
            Err(DoorError::LeasePending { request_id })
        );
    }
    assert_eq!(
        door.complete_call(&mut coords, request_id, true),
        Err(DoorError::LeasePending { request_id })
    );
    assert_eq!(door.trace().len(), trace);
    assert_eq!(door.pending_call_count(), 2);
    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(Json::Null))
        .unwrap();
    assert_eq!(
        host.resume(&mut door, &mut coords, woken),
        [(request_id, Ok(Json::Null))]
    );
    assert_eq!(host.edge().read_text().as_deref(), Some("ready"));
    assert!(next_call_acquires(&mut door, &mut coords));
}

#[test]
fn a_late_wake_cannot_overwrite_a_newer_copy() {
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = make_door(8, Target::Ios, Binding::Real, true);
    let mut host = ClipboardNativeHost::new_real(scratch("late-wake"));
    let holder = hold_pasteboard(&mut door, &mut coords);
    let Ok(HostReply::Pending { request_id }) =
        host.write_text(&mut door, &mut coords, 1, true, "cancelled")
    else {
        panic!("expected the first copy to queue");
    };
    let Ok(HostReply::Pending { request_id: next }) =
        host.write_text(&mut door, &mut coords, 1, true, "new")
    else {
        panic!("expected the second copy to queue");
    };
    let late = door
        .deliver_reply(&mut coords, holder, &Ok(Json::Null))
        .unwrap();
    let ready = door.cancel_call(&mut coords, request_id);
    assert_eq!(
        host.resume(&mut door, &mut coords, ready),
        [(next, Ok(Json::Null))]
    );
    host.resume(&mut door, &mut coords, late.clone());
    assert_eq!(host.edge().read_text().as_deref(), Some("new"));
    assert_eq!(host.pending_count(), 0);
    host.resume(&mut door, &mut coords, late);
    assert!(host.take_unclaimed_wakes().is_empty());
}

#[test]
fn a_replaced_generation_hands_the_pasteboard_to_the_current_copy() {
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = make_door(9, Target::Ios, Binding::Real, true);
    let mut host = ClipboardNativeHost::new_real(scratch("generation"));
    let holder = hold_pasteboard(&mut door, &mut coords);
    let Ok(HostReply::Pending { request_id: old }) =
        host.write_html(&mut door, &mut coords, 1, true, "<b>old</b>")
    else {
        panic!("expected the old write to queue");
    };
    door.advance_generation();
    let Ok(HostReply::Pending { request_id: new }) =
        host.write_text(&mut door, &mut coords, 1, true, "current")
    else {
        panic!("expected the current write to queue");
    };
    let ready = door
        .deliver_reply(&mut coords, holder, &Ok(Json::Null))
        .unwrap();
    let wrong = vec![(new, ready[0].1)];
    assert!(host.resume(&mut door, &mut coords, wrong).is_empty());
    assert_eq!(host.pending_count(), 2);
    assert_eq!(
        host.resume(&mut door, &mut coords, ready),
        [
            (old, Err(DoorError::Cancelled { request_id: old })),
            (new, Ok(Json::Null)),
        ]
    );
    assert!(host.edge().last_html().is_none());
    assert_eq!(host.edge().read_text().as_deref(), Some("current"));
    assert_eq!(door.pending_call_count(), 0);
}

/// Two sessions spill into one directory; answers what went wrong, if anything.
fn neighbour_spills_survive(a: RealClipboardEdge, b: RealClipboardEdge) -> Result<(), String> {
    let mut coords = HostCoordinatorRegistry::default();
    let mut door_a = make_door(10, Target::Android, Binding::Real, true);
    let mut door_b = make_door(11, Target::Android, Binding::Real, true);
    let (mut host_a, mut host_b) = (ClipboardNativeHost::new(a), ClipboardNativeHost::new(b));
    done(host_a.write_sanitized_png_spill(&mut door_a, &mut coords, 1, true, png(b"A"), 99));
    done(host_b.write_sanitized_png_spill(&mut door_b, &mut coords, 1, true, png(b"B"), 99));
    let (path_a, path_b) = (
        host_a.edge().spill_paths().remove(0),
        host_b.edge().spill_paths().remove(0),
    );
    let a_bytes = std::fs::read(&path_a).map_err(|e| e.to_string())?;
    if a_bytes != sanitize_png(&png(b"A")).unwrap() {
        return Err("session B overwrote session A's spill".into());
    }
    host_a.destroy(&mut door_a, &mut coords);
    let b_bytes = std::fs::read(&path_b).map_err(|_| "session A's destroy unlinked B's spill")?;
    if b_bytes != sanitize_png(&png(b"B")).unwrap() {
        return Err("session B's spill changed".into());
    }
    host_b.destroy(&mut door_b, &mut coords);
    if path_b.exists() {
        return Err("session B's destroy left its spill".into());
    }
    Ok(())
}

fn edges(dir: &Path, tag: Option<&str>, seed_overwrite: bool) -> [RealClipboardEdge; 2] {
    [0, 1].map(|_| {
        let mut edge = match tag {
            Some(tag) => RealClipboardEdge::with_session_tag(dir.to_path_buf(), tag.into()),
            None => RealClipboardEdge::new(dir.to_path_buf()),
        };
        edge.seed_overwrite_spills = seed_overwrite;
        edge
    })
}

#[test]
fn two_sessions_sharing_a_spill_directory_keep_their_own_files() {
    let dir = scratch("shared");
    let [a, b] = edges(&dir, None, false);
    neighbour_spills_survive(a, b).unwrap();
    // Even two sessions given one tag never open each other's file.
    let [a, b] = edges(&dir, Some("same"), false);
    neighbour_spills_survive(a, b).unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

/// Seed: spills opened truncating (not `create_new`) under one tag collide, and the check says so.
#[test]
fn seeded_overwriting_spills_are_refused_by_the_shared_directory_check() {
    let dir = scratch("shared-seed");
    let [a, b] = edges(&dir, Some("same"), true);
    let refused = neighbour_spills_survive(a, b).unwrap_err();
    assert_eq!(refused, "session B overwrote session A's spill");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn sessions_are_isolated_and_destroy_refuses_later_calls() {
    let mut coords_a = HostCoordinatorRegistry::default();
    let mut coords_b = HostCoordinatorRegistry::default();
    let mut door_a = make_door(12, Target::Android, Binding::Real, true);
    let mut door_b = make_door(13, Target::Web, Binding::Real, true);
    let mut host_a = ClipboardNativeHost::new_real(scratch("iso-a"));
    let mut host_b = ClipboardNativeHost::new_real(scratch("iso-b"));
    done(host_a.write_text(&mut door_a, &mut coords_a, 1, true, "session-a"));
    done(host_b.write_text(&mut door_b, &mut coords_b, 1, true, "session-b"));
    assert_eq!(
        done(host_a.read_text(&mut door_a, &mut coords_a, 1, true, true)),
        json!({ "text": "session-a" })
    );
    host_a.destroy(&mut door_a, &mut coords_a);
    assert!(matches!(
        host_a.read_text(&mut door_a, &mut coords_a, 1, true, true),
        Err(DoorError::SessionDestroyed { session_id: 12 })
    ));
    assert_eq!(
        done(host_b.read_text(&mut door_b, &mut coords_b, 1, true, true)),
        json!({ "text": "session-b" })
    );
    host_b.destroy(&mut door_b, &mut coords_b);
}

#[test]
fn seeded_clipboard_refuses_missing_grants_activation_and_tvos_target() {
    let mut coords = HostCoordinatorRegistry::default();
    let mut ungranted = make_door(20, Target::Ios, Binding::Real, false);
    let mut host = ClipboardNativeHost::new_real(scratch("refusals"));
    assert!(matches!(
        host.read_text(&mut ungranted, &mut coords, 1, true, true),
        Err(DoorError::GrantDenied { .. })
    ));
    let mut door = make_door(21, Target::Ios, Binding::Real, true);
    assert!(matches!(
        host.read_text(&mut door, &mut coords, 1, false, true),
        Err(DoorError::UserActivationRequired { .. })
    ));
    let grants = SessionGrants::default();
    let mut door_tv = ModuleDoor::new(22, 1, Target::Tvos, vec![schema()], grants, false).unwrap();
    assert!(matches!(
        door_tv.bind_package(
            PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["core".into()]),
            true,
            PermissionState::Granted,
        ),
        Err(DoorError::ProviderFallbackRefused { .. })
    ));
    host.edge_mut().destroy();
    assert!(host.is_destroyed());
}

/// A PNG of exactly `len` bytes: one IDAT chunk fills what IHDR and IEND leave.
fn png_of_len(len: usize) -> Vec<u8> {
    let frame = 8 + 25 + 12 + 12;
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend(make_chunk(b"IHDR", &[0u8; 13]));
    png.extend(make_chunk(b"IDAT", &vec![0x5a; len - frame]));
    png.extend(make_chunk(b"IEND", b""));
    png
}

/// The check: a `writePng`'s JSON door arguments stay within 64 bytes at payloads 1,024
/// times apart, so the door never holds one value per byte (the PNG goes beside them as
/// a typed buffer). Returns `(payload, argument bytes)` pairs.
fn png_door_args_are_constant(
    args_of: impl Fn(Vec<u8>) -> BTreeMap<String, Json>,
) -> Result<Vec<(usize, usize)>, String> {
    let readings: Vec<(usize, usize)> = [1 << 10, 1 << 20]
        .into_iter()
        .map(|len| {
            let args = args_of(png_of_len(len));
            (len, serde_json::to_vec(&args).unwrap().len())
        })
        .collect();
    if readings.iter().any(|&(_, bytes)| bytes > 64) {
        return Err(format!(
            "door arguments grew with the payload: {readings:?}"
        ));
    }
    Ok(readings)
}

#[test]
fn png_door_arguments_carry_none_of_the_bytes() {
    let readings = png_door_args_are_constant(|png| {
        crate::native::Op::WritePng {
            png,
            expires_at_ms: 0,
        }
        .args()
    })
    .unwrap();
    println!("(payload, door argument bytes): {readings:?}");
}

/// Seed: the earlier host passed the PNG to the door as a JSON array of numbers.
#[test]
fn seeded_png_expanded_to_a_json_array_fails_the_argument_check() {
    let err =
        png_door_args_are_constant(|png| BTreeMap::from([("png".into(), json!(png))])).unwrap_err();
    println!("refused: {err}");
    assert!(err.contains("grew with the payload"), "{err}");
}

#[test]
fn a_png_at_the_cap_reaches_its_spill_through_the_door() {
    let dir = scratch("png-cap");
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = make_door(31, Target::Ios, Binding::Real, true);
    let mut host = ClipboardNativeHost::new_real(dir.clone());
    let image = png_of_len(MAX_CLIPBOARD_BYTES);
    assert_eq!(image.len(), MAX_CLIPBOARD_BYTES);
    let started = std::time::Instant::now();
    let reply = host.write_sanitized_png_spill(&mut door, &mut coords, 1, true, image, 9);
    let elapsed = started.elapsed();
    assert_eq!(done(reply), Json::Null);
    let spills = host.edge().spill_paths();
    assert_eq!(spills.len(), 1);
    let written = std::fs::metadata(&spills[0]).unwrap().len();
    assert_eq!(written, MAX_CLIPBOARD_BYTES as u64);
    let over = host.write_sanitized_png_spill(
        &mut door,
        &mut coords,
        1,
        true,
        png_of_len(MAX_CLIPBOARD_BYTES + 1),
        9,
    );
    assert!(
        matches!(&over, Err(DoorError::Custom { code, .. }) if code == "PAYLOAD_TOO_LARGE"),
        "{over:?}"
    );
    println!("{MAX_CLIPBOARD_BYTES} byte PNG admitted and spilled in {elapsed:?}");
    host.destroy(&mut door, &mut coords);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A borrowed PNG that counts the copies made of it.
struct CountedSlice<'a> {
    bytes: &'a [u8],
    copies: &'a std::cell::Cell<usize>,
}

impl AsRef<[u8]> for CountedSlice<'_> {
    fn as_ref(&self) -> &[u8] {
        self.bytes
    }
}

impl From<CountedSlice<'_>> for Vec<u8> {
    fn from(borrowed: CountedSlice<'_>) -> Self {
        borrowed.copies.set(borrowed.copies.get() + 1);
        borrowed.bytes.to_vec()
    }
}

/// What a borrowed-PNG entry point is called with.
type BorrowedEntry<'a> = dyn Fn(
        &mut ClipboardNativeHost,
        &mut ModuleDoor,
        &mut HostCoordinatorRegistry,
        CountedSlice,
    ) -> Result<HostReply, DoorError>
    + 'a;

/// The check: through `entry`, a borrowed PNG one byte over the cap is refused
/// `PAYLOAD_TOO_LARGE` with no copy made and nothing reaching the door, and one at the
/// cap is copied exactly once.
fn borrowed_over_cap_is_refused_uncopied(entry: &BorrowedEntry) -> Result<(), String> {
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = make_door(32, Target::Ios, Binding::Real, true);
    let mut host = ClipboardNativeHost::new_real(scratch("borrowed-cap"));
    let image = png(b"p");
    host.max_bytes = image.len() - 1;
    let copies = std::cell::Cell::new(0);
    let traced = door.trace().len();
    let over = CountedSlice {
        bytes: &image,
        copies: &copies,
    };
    let reply = entry(&mut host, &mut door, &mut coords, over);
    if !matches!(&reply, Err(DoorError::Custom { code, .. }) if code == "PAYLOAD_TOO_LARGE") {
        return Err(format!("an over-cap borrowed PNG got {reply:?}"));
    }
    if copies.get() != 0 || door.trace().len() != traced {
        return Err(format!(
            "an over-cap borrowed PNG was copied {} time(s) and added {} door event(s)",
            copies.get(),
            door.trace().len() - traced
        ));
    }
    host.max_bytes = image.len();
    let at_cap = CountedSlice {
        bytes: &image,
        copies: &copies,
    };
    let reply = entry(&mut host, &mut door, &mut coords, at_cap);
    if !matches!(reply, Ok(HostReply::Done(Json::Null))) || copies.get() != 1 {
        return Err(format!(
            "a PNG at the cap got {reply:?} and was copied {} time(s)",
            copies.get()
        ));
    }
    host.destroy(&mut door, &mut coords);
    Ok(())
}

#[test]
fn a_borrowed_png_over_the_cap_is_refused_before_it_is_copied() {
    borrowed_over_cap_is_refused_uncopied(&|host, door, coords, png| {
        host.write_sanitized_png_spill(door, coords, 1, true, png, 9)
    })
    .unwrap();
    // The plain `&[u8]` entry point: refused on its length; nothing reaches the door.
    let mut coords = HostCoordinatorRegistry::default();
    let mut door = make_door(33, Target::Ios, Binding::Real, true);
    let mut host = ClipboardNativeHost::new_real(scratch("borrowed-slice"));
    let image = png(b"p");
    host.max_bytes = image.len() - 1;
    let traced = door.trace().len();
    let reply =
        host.write_sanitized_png_spill(&mut door, &mut coords, 1, true, image.as_slice(), 9);
    assert!(
        matches!(&reply, Err(DoorError::Custom { code, .. }) if code == "PAYLOAD_TOO_LARGE"),
        "{reply:?}"
    );
    assert_eq!(door.trace().len(), traced);
    assert!(host.edge().spill_paths().is_empty());
}

/// Seed: the earlier entry point converted to an owned `Vec` before checking the length,
/// so a borrowed slice over the cap was copied first.
#[test]
fn seeded_copy_before_the_length_check_is_refused() {
    let err = borrowed_over_cap_is_refused_uncopied(&|host, door, coords, png| {
        let owned: Vec<u8> = png.into();
        host.write_sanitized_png_spill(door, coords, 1, true, owned, 9)
    })
    .unwrap_err();
    println!("refused: {err}");
    assert!(err.contains("was copied 1 time(s)"), "{err}");
}
