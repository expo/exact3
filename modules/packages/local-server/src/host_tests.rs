//! `LocalServerNativeHost` behind the door: queued calls, refused arguments, and replies
//! the door refuses.
use crate::server::{HostReply, LocalServerNativeHost, MAX_REDIRECT_URI_BYTES};
use crate::{schema, PACKAGE_ID};
use exact_module_door::lease::{Admission, HostCoordinatorRegistry};
use exact_module_door::{
    Binding, CallOrigin, DoorError, ModuleDoor, PermissionState, SessionGrants,
};
use exact_module_schema::predicates::{PredicateOp, PredicateTerm, ResponsePredicate};
use exact_module_schema::Target;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

fn real_door(session_id: u64) -> (ModuleDoor, HostCoordinatorRegistry) {
    let mut grants = SessionGrants::default();
    grants.capabilities.insert("net.listen.loopback".into());
    let mut door =
        ModuleDoor::new(session_id, 1, Target::Ios, vec![schema()], grants, false).expect("door");
    door.bind_package(
        PACKAGE_ID,
        "default",
        Binding::Real,
        BTreeSet::from(["loopback".into()]),
        true,
        PermissionState::Granted,
    )
    .expect("bind");
    (door, HostCoordinatorRegistry::default())
}

/// Admits a call on the `listeners` lease directly, as another in-flight call would hold it.
fn hold_listeners(door: &mut ModuleDoor, coords: &mut HostCoordinatorRegistry) -> u64 {
    let (ctx, admission) = door
        .admit_call(
            coords,
            PACKAGE_ID,
            "closeListener",
            &BTreeMap::from([("listenerId".into(), json!(99))]),
            7,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )
        .expect("holder admitted");
    assert!(matches!(admission, Admission::Acquired(_)), "{admission:?}");
    ctx.request_id
}

/// The check every queue case ends with: the `listeners` lease is free again, so a
/// fresh call is admitted, runs and completes at once.
fn fresh_call_completes(
    host: &mut LocalServerNativeHost,
    door: &mut ModuleDoor,
    coords: &mut HostCoordinatorRegistry,
) -> Result<(), String> {
    match host.close_listener(door, coords, 1, 4242) {
        Ok(HostReply::Done(serde_json::Value::Bool(false))) => Ok(()),
        other => Err(format!(
            "a fresh call after the queue drained gave {other:?}"
        )),
    }
}

#[test]
fn a_queued_bind_runs_only_when_the_holder_releases_its_lease() {
    let (mut door, mut coords) = real_door(11);
    let mut host = LocalServerNativeHost::new_real();
    let holder = hold_listeners(&mut door, &mut coords);

    let HostReply::Pending { request_id: bind } = host
        .bind_loopback(&mut door, &mut coords, 1, "127.0.0.1", 0)
        .unwrap()
    else {
        panic!("a bind behind a held lease must wait");
    };
    let HostReply::Pending { request_id: close } =
        host.close_listener(&mut door, &mut coords, 1, 1).unwrap()
    else {
        panic!("a close behind a held lease must wait");
    };
    assert_eq!(host.active_listener_count(), 0, "a queued bind ran early");
    assert_eq!(host.queued_call_count(), 2);
    assert_eq!(door.pending_call_count(), 3);

    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(json!(false)))
        .unwrap();
    let replies = host.resume(&mut door, &mut coords, woken);
    let ids: Vec<u64> = replies.iter().map(|(id, _)| *id).collect();
    assert_eq!(
        ids,
        vec![bind, close],
        "the bind's completion wakes the close"
    );
    let bound = replies[0].1.as_ref().unwrap();
    assert_eq!(bound["listenerId"], json!(1));
    assert!(bound["address"]
        .as_str()
        .unwrap()
        .starts_with("http://127.0.0.1:"));
    assert_eq!(replies[1].1, Ok(json!(true)));
    assert_eq!(host.queued_call_count(), 0);
    assert_eq!(host.active_listener_count(), 0);
    assert_eq!(door.pending_call_count(), 0);
    fresh_call_completes(&mut host, &mut door, &mut coords).unwrap();
}

#[test]
fn seeded_early_close_reply_leaves_the_listener_queue_runnable() {
    let (mut door, mut coords) = real_door(13);
    let mut host = LocalServerNativeHost::new_real();
    let holder = hold_listeners(&mut door, &mut coords);
    let HostReply::Pending { request_id } =
        host.close_listener(&mut door, &mut coords, 1, 5).unwrap()
    else {
        panic!("the close must wait for the listener lease");
    };
    assert_eq!(
        door.deliver_reply(&mut coords, request_id, &Ok(json!(false))),
        Err(DoorError::LeasePending { request_id })
    );
    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(json!(false)))
        .unwrap();
    assert_eq!(
        host.resume(&mut door, &mut coords, woken),
        [(request_id, Ok(json!(false)))]
    );
    fresh_call_completes(&mut host, &mut door, &mut coords).unwrap();
}

#[test]
fn destroy_drops_queued_calls_without_running_them() {
    let (mut door, mut coords) = real_door(14);
    let mut host = LocalServerNativeHost::new_real();
    hold_listeners(&mut door, &mut coords);
    host.bind_loopback(&mut door, &mut coords, 1, "127.0.0.1", 0)
        .unwrap();
    assert_eq!(host.queued_call_count(), 1);
    host.destroy(&mut door, &mut coords);
    assert_eq!(host.queued_call_count(), 0);
    assert_eq!(host.active_listener_count(), 0);
    assert!(host.resume(&mut door, &mut coords, Vec::new()).is_empty());
}

#[test]
fn an_oauth_path_or_redirect_uri_is_refused_before_admission_or_binding() {
    let (mut door, mut coords) = real_door(15);
    let mut host = LocalServerNativeHost::new_real();
    // `http://127.0.0.1:65535` is 22 bytes, so a 490-byte path is the longest admitted.
    let widest = format!("/{}", "p".repeat(MAX_REDIRECT_URI_BYTES - 22 - 1));
    let over = format!("{widest}q");
    for (path, field) in [
        ("auth", "callbackPath"),
        ("/auth?x=1", "callbackPath"),
        ("/a/../b", "callbackPath"),
        ("/a b", "callbackPath"),
        (over.as_str(), "callbackPath"),
    ] {
        let before = door.trace().len();
        let err = host
            .bind_oauth_callback(&mut door, &mut coords, 1, "127.0.0.1", path, "nonce")
            .unwrap_err();
        assert!(
            matches!(&err, DoorError::InvalidArgument { field: f, .. } if f == field),
            "{path:?}: {err:?}"
        );
        assert_eq!(door.trace().len(), before, "{path:?} reached the door");
        assert_eq!(host.active_listener_count(), 0, "{path:?} bound a socket");
    }
    let err = host
        .bind_oauth_callback(&mut door, &mut coords, 1, "127.0.0.1", "/auth", "")
        .unwrap_err();
    assert!(matches!(err, DoorError::InvalidArgument { .. }), "{err:?}");
    let reply = host
        .bind_oauth_callback(&mut door, &mut coords, 1, "127.0.0.1", &widest, "nonce")
        .unwrap();
    let HostReply::Done(listener) = reply else {
        panic!("the widest admitted path must bind");
    };
    assert!(listener["address"].as_str().unwrap().len() <= MAX_REDIRECT_URI_BYTES);
    host.destroy(&mut door, &mut coords);
}

fn refuse_every_bind_reply(door: &mut ModuleDoor) {
    door.register_response_predicates(
        PACKAGE_ID,
        vec![ResponsePredicate {
            name: "seeded-refusal".into(),
            operation: "bindLoopback".into(),
            lhs: PredicateTerm::ReplyField {
                field: "listenerId".into(),
            },
            op: PredicateOp::Eq,
            rhs: PredicateTerm::IntLit { value: 0 },
            admission: true,
        }],
    );
}

/// The check: when the door refuses a bind's reply, the host keeps no listener and the
/// lease is free again.
fn refused_reply_keeps_nothing(
    host: &mut LocalServerNativeHost,
    door: &mut ModuleDoor,
    coords: &mut HostCoordinatorRegistry,
    reply: Result<HostReply, DoorError>,
) -> Result<(), String> {
    if !matches!(reply, Err(DoorError::ProtocolViolation { .. })) {
        return Err(format!("the door's refusal was not returned: {reply:?}"));
    }
    if host.active_listener_count() != 0 {
        return Err(format!(
            "{} listener(s) kept after the door refused the reply",
            host.active_listener_count()
        ));
    }
    fresh_call_completes(host, door, coords)
}

#[test]
fn a_reply_the_door_refuses_keeps_no_listener_or_server() {
    let (mut door, mut coords) = real_door(16);
    refuse_every_bind_reply(&mut door);
    let mut host = LocalServerNativeHost::new_real();
    let reply = host.bind_loopback(&mut door, &mut coords, 1, "127.0.0.1", 0);
    refused_reply_keeps_nothing(&mut host, &mut door, &mut coords, reply).unwrap();
    let reply = host.bind_oauth_callback(&mut door, &mut coords, 1, "127.0.0.1", "/cb", "n");
    refused_reply_keeps_nothing(&mut host, &mut door, &mut coords, reply).unwrap();
}

/// Seed: a host that keeps its listener before the door accepts the reply.
#[test]
fn seeded_listener_kept_before_the_reply_is_refused() {
    let (mut door, mut coords) = real_door(17);
    refuse_every_bind_reply(&mut door);
    // The keep-first host's listener, bound and kept before the door saw its reply.
    let mut keep_first = LocalServerNativeHost::new_real();
    let (mut other, mut other_coords) = real_door(18);
    keep_first
        .bind_loopback(&mut other, &mut other_coords, 1, "127.0.0.1", 0)
        .unwrap();
    let (ctx, _) = door
        .admit_call(
            &mut coords,
            PACKAGE_ID,
            "bindLoopback",
            &BTreeMap::from([
                ("host".into(), json!("127.0.0.1")),
                ("port".into(), json!(0)),
            ]),
            1,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )
        .unwrap();
    let reply = door
        .deliver_reply(
            &mut coords,
            ctx.request_id,
            &Ok(json!({"listenerId": 1, "address": "http://127.0.0.1:1"})),
        )
        .map(|_| HostReply::Done(json!(null)));
    let err =
        refused_reply_keeps_nothing(&mut keep_first, &mut door, &mut coords, reply).unwrap_err();
    println!("refused: {err}");
    assert!(err.contains("kept after the door refused"), "{err}");
}

/// The check: a close queued behind a bind whose reply the door refuses still runs,
/// the queue drains, and the lease is free again.
fn close_behind_refused_bind_runs(
    host: &mut LocalServerNativeHost,
    door: &mut ModuleDoor,
    coords: &mut HostCoordinatorRegistry,
    close: u64,
    replies: &[(u64, Result<serde_json::Value, DoorError>)],
) -> Result<(), String> {
    match replies.iter().find(|(id, _)| *id == close) {
        Some((_, Ok(serde_json::Value::Bool(false)))) => {}
        other => {
            return Err(format!(
            "the close behind the refused bind did not run ({other:?}); {} call(s) still queued",
            host.queued_call_count()
        ))
        }
    }
    if host.queued_call_count() != 0 || door.pending_call_count() != 0 {
        return Err(format!(
            "{} queued, {} pending after the queue drained",
            host.queued_call_count(),
            door.pending_call_count()
        ));
    }
    fresh_call_completes(host, door, coords)
}

#[test]
fn a_close_queued_behind_a_refused_bind_is_woken_and_runs() {
    let (mut door, mut coords) = real_door(19);
    refuse_every_bind_reply(&mut door);
    let mut host = LocalServerNativeHost::new_real();
    let holder = hold_listeners(&mut door, &mut coords);
    let HostReply::Pending { request_id: bind } = host
        .bind_loopback(&mut door, &mut coords, 1, "127.0.0.1", 0)
        .unwrap()
    else {
        panic!("a bind behind a held lease must wait");
    };
    let HostReply::Pending { request_id: close } =
        host.close_listener(&mut door, &mut coords, 1, 1).unwrap()
    else {
        panic!("a close behind a held lease must wait");
    };
    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(json!(false)))
        .unwrap();
    let replies = host.resume(&mut door, &mut coords, woken);
    assert!(
        matches!(replies.first(), Some((id, Err(DoorError::ProtocolViolation { .. }))) if *id == bind),
        "{replies:?}"
    );
    close_behind_refused_bind_runs(&mut host, &mut door, &mut coords, close, &replies).unwrap();
    assert_eq!(host.active_listener_count(), 0);
}

/// Seed: the earlier hosts read the woken calls only from an accepted reply, so a
/// refused bind left the close behind it queued with the lease.
#[test]
fn seeded_waking_only_on_accepted_replies_strands_the_close() {
    let (mut door, mut coords) = real_door(20);
    refuse_every_bind_reply(&mut door);
    let mut host = LocalServerNativeHost::new_real();
    let holder = hold_listeners(&mut door, &mut coords);
    let (bind, _) = door
        .admit_call(
            &mut coords,
            PACKAGE_ID,
            "bindLoopback",
            &BTreeMap::from([
                ("host".into(), json!("127.0.0.1")),
                ("port".into(), json!(0)),
            ]),
            1,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )
        .unwrap();
    let HostReply::Pending { request_id: close } =
        host.close_listener(&mut door, &mut coords, 1, 1).unwrap()
    else {
        panic!("a close behind a held lease must wait");
    };
    door.deliver_reply(&mut coords, holder, &Ok(json!(false)))
        .unwrap();
    let refused = door.deliver_reply(
        &mut coords,
        bind.request_id,
        &Ok(json!({"listenerId": 1, "address": "http://127.0.0.1:1"})),
    );
    let woken = refused.unwrap_or_default();
    let replies = host.resume(&mut door, &mut coords, woken);
    let err = close_behind_refused_bind_runs(&mut host, &mut door, &mut coords, close, &replies)
        .unwrap_err();
    println!("refused: {err}");
    assert!(err.contains("did not run"), "{err}");
}

/// The check: every OAuth server the door refused was bound, and its port no longer
/// accepts a connection.
fn refused_servers_released(addrs: &[SocketAddr]) -> Result<(), String> {
    if addrs.is_empty() {
        return Err("no OAuth server was bound and refused".into());
    }
    for addr in addrs {
        if TcpStream::connect_timeout(addr, Duration::from_millis(500)).is_ok() {
            return Err(format!("the refused server at {addr} still accepts"));
        }
    }
    Ok(())
}

/// The same queue through `bind_oauth_callback`: the refused OAuth bind's server is shut
/// down, the close queued behind it (for the id it would have had) runs and answers
/// `false`, the queue drains, and the lease is free again.
#[test]
fn a_close_queued_behind_a_refused_oauth_bind_is_woken_and_runs() {
    let (mut door, mut coords) = real_door(21);
    refuse_every_bind_reply(&mut door);
    let mut host = LocalServerNativeHost::new_real();
    let holder = hold_listeners(&mut door, &mut coords);
    let HostReply::Pending { request_id: bind } = host
        .bind_oauth_callback(&mut door, &mut coords, 1, "127.0.0.1", "/cb", "n")
        .unwrap()
    else {
        panic!("an OAuth bind behind a held lease must wait");
    };
    let HostReply::Pending { request_id: close } = host
        .close_listener(&mut door, &mut coords, 1, 1_000_001)
        .unwrap()
    else {
        panic!("a close behind a held lease must wait");
    };
    let woken = door
        .deliver_reply(&mut coords, holder, &Ok(json!(false)))
        .unwrap();
    let replies = host.resume(&mut door, &mut coords, woken);
    assert!(
        matches!(replies.first(), Some((id, Err(DoorError::ProtocolViolation { .. }))) if *id == bind),
        "{replies:?}"
    );
    close_behind_refused_bind_runs(&mut host, &mut door, &mut coords, close, &replies).unwrap();
    assert_eq!(host.active_listener_count(), 0);
    refused_servers_released(&host.refused_oauth).unwrap();
}

/// Seed: a refused OAuth server left running is refused by the release check.
#[test]
fn seeded_refused_oauth_server_left_running_is_refused() {
    let running = crate::callback::LoopbackOAuthServer::bind("127.0.0.1", 0, "/cb", "n").unwrap();
    let err = refused_servers_released(&[running.local_addr()]).unwrap_err();
    println!("refused: {err}");
    assert!(err.contains("still accepts"), "{err}");
}
