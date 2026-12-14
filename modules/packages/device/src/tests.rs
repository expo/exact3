use crate::*;

#[test]
fn device_monitor_coalesces_signals_without_idle_ticks_and_cleans_up_on_destroy() {
    schema().validate().unwrap();
    let info = read_host_device_info();
    assert!(!info.os.is_empty() && info.logical_cpus >= 1);

    let mut mon = DeviceMonitorSession::new(HostClockMode::HeadlessSessionClock, 0);
    assert_eq!(mon.network_armed_deadline(), None);

    // Burst of 3 signals inside 16 ms coalesces into one turn!
    mon.push_network(
        10,
        NetworkSnapshot {
            connection: ConnectionKind::Cellular,
            is_internet_reachable: Some(true),
            save_data: true,
            expensive: true,
        },
    );
    mon.push_network(
        15,
        NetworkSnapshot {
            connection: ConnectionKind::Wifi,
            is_internet_reachable: Some(true),
            save_data: false,
            expensive: false,
        },
    );
    assert_eq!(mon.network_armed_deadline(), Some(26));
    let delivered = mon.poll_network_clock(26).unwrap();
    assert_eq!(delivered.connection, ConnectionKind::Wifi);
    assert!(!delivered.save_data);
    assert_eq!(mon.network_armed_deadline(), None); // Zero idle ticks!

    mon.destroy();
    assert!(mon.is_destroyed());
    mon.push_network(
        30,
        NetworkSnapshot {
            connection: ConnectionKind::None,
            is_internet_reachable: Some(false),
            save_data: false,
            expensive: false,
        },
    );
    assert_eq!(mon.network_armed_deadline(), None);
}

#[test]
fn unsettled_network_answers_unknown_at_the_bound_and_android_battery_keeps_exact_flags() {
    let mon = DeviceMonitorSession::new(HostClockMode::HeadlessSessionClock, 100);
    // Before the bound with no callback: still waiting.
    assert_eq!(mon.settled_network(200), None);
    // At the bound with no callback: unknown, reachability not claimed either way.
    let settled = mon.settled_network(100 + NETWORK_SETTLE_BOUND_MS).unwrap();
    assert_eq!(settled.connection, ConnectionKind::Unknown);
    assert_eq!(settled.is_internet_reachable, None);
    assert!(!mon.is_settled());

    let bat = normalize_android_battery(85.0, true, false);
    assert!((bat.level - 0.85).abs() < 1e-6);
    assert!(bat.charging);
    assert!(!bat.low_power_mode);
}

#[test]
fn native_device_host_matches_l1_door_trace_parity_and_isolates_two_sessions() {
    use crate::native::{DeviceNativeHost, HostReply};
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{
        Binding, CallOrigin, DoorError, ModuleDoor, PermissionState, SessionGrants,
    };
    use exact_module_doubles::{compare_door_traces, L0Interpreter, L1SessionHost};
    use std::collections::{BTreeMap, BTreeSet};

    // L0 schema evaluation works cleanly.
    let l0 = L0Interpreter::new(schema());
    assert!(l0.evaluate_operation("getInfo").is_ok());
    assert!(l0.evaluate_operation("getNetwork").is_ok());

    let make_door = |session_id: u64, binding: Binding| {
        let mut door = ModuleDoor::new(
            session_id,
            1,
            Target::Ios,
            vec![schema()],
            SessionGrants::default(),
            false,
        )
        .unwrap();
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
    };

    // Run canonical scenario under Binding::Double (L1SessionHost).
    let mut coords_double = HostCoordinatorRegistry::default();
    let mut door_double = make_door(1, Binding::Double);
    let mut l1 = L1SessionHost::new(PACKAGE_ID, "default", Binding::Double, DeviceReducer);
    l1.call(
        &mut door_double,
        &mut coords_double,
        "getInfo",
        BTreeMap::new(),
        1,
        CallOrigin::App,
        false,
        true,
        None,
    )
    .unwrap();
    l1.call(
        &mut door_double,
        &mut coords_double,
        "getNetwork",
        BTreeMap::new(),
        1,
        CallOrigin::App,
        false,
        true,
        None,
    )
    .unwrap();
    door_double.destroy(&mut coords_double);

    // Run canonical scenario under Binding::Real (DeviceNativeHost).
    let mut coords_real = HostCoordinatorRegistry::default();
    let mut door_real = make_door(2, Binding::Real);
    let mut native = DeviceNativeHost::new_real(HostClockMode::HeadlessSessionClock, 0);
    let (info, net) = native
        .run_canonical_scenario(&mut door_real, &mut coords_real)
        .unwrap();
    assert_eq!(door_real.pending_call_count(), 0);
    assert!(info["logicalCpus"].as_u64().unwrap() >= 1);
    assert_eq!(net["connection"], "wifi");
    assert_eq!(native.emitted_network_changes().len(), 1);
    assert!(native.is_destroyed());

    compare_door_traces(door_double.trace(), door_real.trace()).unwrap();

    // Two concurrent real sessions stay strictly isolated.
    let mut coords_a = HostCoordinatorRegistry::default();
    let mut coords_b = HostCoordinatorRegistry::default();
    let mut door_a = make_door(10, Binding::Real);
    let mut door_b = make_door(11, Binding::Real);
    let mut host_a = DeviceNativeHost::new_real(HostClockMode::HeadlessSessionClock, 0);
    let mut host_b = DeviceNativeHost::new_real(HostClockMode::HeadlessSessionClock, 0);

    host_a.observe_network(
        10,
        NetworkSnapshot {
            connection: ConnectionKind::Cellular,
            is_internet_reachable: Some(true),
            save_data: true,
            expensive: true,
        },
    );
    host_b.observe_network(
        10,
        NetworkSnapshot {
            connection: ConnectionKind::Ethernet,
            is_internet_reachable: Some(true),
            save_data: false,
            expensive: false,
        },
    );

    assert_eq!(
        host_a.get_network(&mut door_a, &mut coords_a, 1).unwrap(),
        HostReply::Done(serde_json::json!({
            "connection": "cellular", "isInternetReachable": true, "saveData": true
        }))
    );
    assert_eq!(
        host_b.get_network(&mut door_b, &mut coords_b, 1).unwrap(),
        HostReply::Done(serde_json::json!({
            "connection": "ethernet", "isInternetReachable": true, "saveData": false
        }))
    );

    host_a.destroy(&mut door_a, &mut coords_a);
    assert!(matches!(
        host_a.get_info(&mut door_a, &mut coords_a, 1),
        Err(DoorError::SessionDestroyed { session_id: 10 })
    ));
    // Session B remains live and unaffected.
    assert!(host_b.get_info(&mut door_b, &mut coords_b, 1).is_ok());
    host_b.destroy(&mut door_b, &mut coords_b);
}

#[test]
fn seeded_post_destroy_native_device_call_is_refused() {
    use crate::native::DeviceNativeHost;
    use exact_module_door::lease::HostCoordinatorRegistry;
    use exact_module_door::{Binding, DoorError, ModuleDoor, PermissionState, SessionGrants};
    use std::collections::BTreeSet;

    let mut coords = HostCoordinatorRegistry::default();
    let mut door = ModuleDoor::new(
        42,
        1,
        Target::Macos,
        vec![schema()],
        SessionGrants::default(),
        false,
    )
    .unwrap();
    door.bind_package(
        PACKAGE_ID,
        "default",
        Binding::Real,
        BTreeSet::from(["core".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    let mut host = DeviceNativeHost::new_real(HostClockMode::HeadlessSessionClock, 0);
    host.destroy(&mut door, &mut coords);
    assert!(matches!(
        host.get_network(&mut door, &mut coords, 1),
        Err(DoorError::SessionDestroyed { session_id: 42 })
    ));
}

fn snapshot(connection: ConnectionKind, reachable: Option<bool>) -> NetworkSnapshot {
    NetworkSnapshot {
        connection,
        is_internet_reachable: reachable,
        save_data: false,
        expensive: false,
    }
}

fn real_door(session_id: u64) -> exact_module_door::ModuleDoor {
    use exact_module_door::{Binding, ModuleDoor, PermissionState, SessionGrants};
    let mut door = ModuleDoor::new(
        session_id,
        1,
        Target::Ios,
        vec![schema()],
        SessionGrants::default(),
        false,
    )
    .unwrap();
    door.bind_package(
        PACKAGE_ID,
        "default",
        Binding::Real,
        std::collections::BTreeSet::from(["core".into()]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    door
}

/// The settle rules, run through the host and its door with the edge `make` builds for a
/// session started at clock zero:
/// 1. a read before the first callback waits, and the first callback answers it;
/// 2. a read with no callback answers `unknown` / not claimed at the bound, not before;
/// 3. a reachable path of unknown transport (VPN, Bluetooth) stays online past the bound.
fn check_settle<E: crate::native::DeviceEdge>(make: impl Fn() -> E) -> Result<(), String> {
    use crate::native::{DeviceNativeHost, HostReply};
    use exact_module_door::lease::HostCoordinatorRegistry;
    use serde_json::json;

    let mut coords = HostCoordinatorRegistry::default();
    let mut door = real_door(60);
    let mut host = DeviceNativeHost::new(make(), 0);
    let HostReply::Pending { request_id } = host.get_network(&mut door, &mut coords, 1).unwrap()
    else {
        return Err("a read at clock zero answered before the first callback".into());
    };
    if !host.settle_pending(&mut door, &mut coords).is_empty() {
        return Err("a waiting read was answered with no callback".into());
    }
    host.observe_network(10, snapshot(ConnectionKind::Wifi, Some(true)));
    let replies = host.settle_pending(&mut door, &mut coords);
    let wifi = json!({"connection": "wifi", "isInternetReachable": true, "saveData": false});
    if replies.len() != 1 || replies[0].0 != request_id || replies[0].1 != Ok(wifi) {
        return Err(format!("the first callback answered {replies:?}"));
    }
    if door.pending_call_count() != 0 {
        return Err("the answered read kept its call open".into());
    }

    let mut door = real_door(61);
    let mut host = DeviceNativeHost::new(make(), 0);
    let first = host.get_network(&mut door, &mut coords, 1).unwrap();
    if !matches!(first, HostReply::Pending { .. }) {
        return Err(format!(
            "an unsettled read answered at clock zero: {first:?}"
        ));
    }
    host.advance_clock(NETWORK_SETTLE_BOUND_MS - 1);
    if !host.settle_pending(&mut door, &mut coords).is_empty() {
        return Err("an unsettled read was answered before the bound".into());
    }
    host.advance_clock(NETWORK_SETTLE_BOUND_MS);
    let unknown = json!({"connection": "unknown", "isInternetReachable": null, "saveData": false});
    let replies = host.settle_pending(&mut door, &mut coords);
    if replies.len() != 1 || replies[0].1 != Ok(unknown) {
        return Err(format!(
            "an unsettled read answered {replies:?} at the bound"
        ));
    }

    let mut door = real_door(62);
    let mut host = DeviceNativeHost::new(make(), 0);
    host.observe_network(10, snapshot(ConnectionKind::Unknown, Some(true)));
    host.advance_clock(NETWORK_SETTLE_BOUND_MS + 100);
    let vpn = json!({"connection": "unknown", "isInternetReachable": true, "saveData": false});
    let answered = host.get_network(&mut door, &mut coords, 1).unwrap();
    if answered != HostReply::Done(vpn) {
        return Err(format!(
            "a reachable VPN path read {answered:?} past the bound"
        ));
    }
    Ok(())
}

#[test]
fn network_reads_wait_for_the_first_callback_and_keep_a_vpn_online() {
    check_settle(|| native::RealDeviceEdge::new(HostClockMode::HeadlessSessionClock, 0)).unwrap();
}

/// Seed: the host's clock clamped to the bound (`now_ms.max(500)`).
struct ClampedClockEdge(native::RealDeviceEdge);

/// Seed: settled means "transport known", so an unknown transport is never settled.
struct TransportSettleEdge {
    inner: native::RealDeviceEdge,
    last: Option<NetworkSnapshot>,
}

macro_rules! forward_edge {
    ($inner:tt) => {
        fn read_info(&self) -> StaticDeviceInfo {
            self.$inner.read_info()
        }
        fn poll_network_change(&mut self, now_ms: u64) -> Option<NetworkSnapshot> {
            self.$inner.poll_network_change(now_ms)
        }
        fn destroy(&mut self) {
            self.$inner.destroy()
        }
        fn is_destroyed(&self) -> bool {
            self.$inner.is_destroyed()
        }
    };
}

impl native::DeviceEdge for ClampedClockEdge {
    forward_edge!(0);
    fn push_network(&mut self, now_ms: u64, snapshot: NetworkSnapshot) {
        self.0.push_network(now_ms, snapshot)
    }
    fn settled_network(&self, now_ms: u64) -> Option<NetworkSnapshot> {
        self.0.settled_network(now_ms.max(NETWORK_SETTLE_BOUND_MS))
    }
}

impl native::DeviceEdge for TransportSettleEdge {
    forward_edge!(inner);
    fn push_network(&mut self, now_ms: u64, snapshot: NetworkSnapshot) {
        self.last = Some(snapshot.clone());
        self.inner.push_network(now_ms, snapshot)
    }
    fn settled_network(&self, now_ms: u64) -> Option<NetworkSnapshot> {
        match &self.last {
            Some(s) if s.connection != ConnectionKind::Unknown => Some(s.clone()),
            _ if now_ms >= NETWORK_SETTLE_BOUND_MS => Some(snapshot(ConnectionKind::Unknown, None)),
            _ => None,
        }
    }
}

#[test]
fn seeded_clock_clamped_to_the_bound_answers_before_the_first_callback() {
    let err = check_settle(|| {
        ClampedClockEdge(native::RealDeviceEdge::new(
            HostClockMode::HeadlessSessionClock,
            0,
        ))
    })
    .unwrap_err();
    assert!(err.contains("before the first callback"), "{err}");
}

#[test]
fn seeded_transport_based_settle_takes_a_vpn_offline() {
    let err = check_settle(|| TransportSettleEdge {
        inner: native::RealDeviceEdge::new(HostClockMode::HeadlessSessionClock, 0),
        last: None,
    })
    .unwrap_err();
    assert!(err.contains("VPN"), "{err}");
}

/// A `getNetwork` queued behind a held `network` lease runs only when the holder releases
/// it, and leaves no lease behind: the next read is granted at once. `early` replays the
/// defect this guards (a queued call answered at admission).
fn check_queued_read(early: bool) -> Result<(), String> {
    use crate::native::{DeviceNativeHost, HostReply};
    use exact_module_door::lease::{Admission, HostCoordinatorRegistry};
    use exact_module_door::CallOrigin;
    use serde_json::json;
    use std::collections::BTreeMap;

    let mut coords = HostCoordinatorRegistry::default();
    let mut door = real_door(70);
    let mut host = DeviceNativeHost::new_real(HostClockMode::HeadlessSessionClock, 0);
    host.observe_network(1, snapshot(ConnectionKind::Wifi, Some(true)));
    let wifi = json!({"connection": "wifi", "isInternetReachable": true, "saveData": false});
    let admit = |door: &mut exact_module_door::ModuleDoor, coords: &mut HostCoordinatorRegistry| {
        door.admit_call(
            coords,
            PACKAGE_ID,
            "getNetwork",
            &BTreeMap::new(),
            99,
            CallOrigin::App,
            false,
            true,
            false,
            None,
            None,
        )
        .unwrap()
    };
    let (holder, held) = admit(&mut door, &mut coords);
    assert!(matches!(held, Admission::Acquired(_)));

    let request_id = match host.get_network(&mut door, &mut coords, 1).unwrap() {
        HostReply::Pending { request_id } => request_id,
        done => return Err(format!("a read behind a held lease answered {done:?}")),
    };
    if early {
        let result = door.deliver_reply(&mut coords, request_id, &Ok(wifi.clone()));
        assert_eq!(
            result,
            Err(exact_module_door::DoorError::LeasePending { request_id })
        );
    }
    let woken = door
        .deliver_reply(&mut coords, holder.request_id, &Ok(wifi.clone()))
        .unwrap();
    let replies = host.resume(&mut door, &mut coords, woken);
    if replies != vec![(request_id, Ok(wifi.clone()))] {
        return Err(format!("the woken read answered {replies:?}"));
    }
    match host.get_network(&mut door, &mut coords, 1).unwrap() {
        HostReply::Done(v) if v == wifi && door.pending_call_count() == 0 => Ok(()),
        other => Err(format!(
            "the next read stayed queued behind a leaked lease: {other:?}, {} pending",
            door.pending_call_count()
        )),
    }
}

#[test]
fn queued_network_read_runs_when_the_holder_releases_and_leaks_no_lease() {
    check_queued_read(false).unwrap();
}

#[test]
fn seeded_queued_read_answered_at_admission_waits_for_its_lease() {
    check_queued_read(true).unwrap();
}

/// A network edge that keeps every callback and hands out one per clock tick: the
/// excess-work implementation the cost law refuses.
struct UncoalescedNetworkEdge {
    queue: std::collections::VecDeque<NetworkSnapshot>,
    destroyed: bool,
}

impl native::DeviceEdge for UncoalescedNetworkEdge {
    fn read_info(&self) -> StaticDeviceInfo {
        read_host_device_info()
    }
    fn push_network(&mut self, _now_ms: u64, snapshot: NetworkSnapshot) {
        self.queue.push_back(snapshot);
    }
    fn settled_network(&self, _now_ms: u64) -> Option<NetworkSnapshot> {
        self.queue.back().cloned()
    }
    fn poll_network_change(&mut self, _now_ms: u64) -> Option<NetworkSnapshot> {
        self.queue.pop_front()
    }
    fn destroy(&mut self) {
        self.destroyed = true;
    }
    fn is_destroyed(&self) -> bool {
        self.destroyed
    }
}

/// Cost law of `networkChanges`: P callbacks over W 16 ms windows are P constant-time
/// writes of one pending slot; the stream emits exactly one item per window that had a
/// callback and none in windows without one (one armed deadline, no idle ticks).
fn check_network_law<E: native::DeviceEdge>(make: impl Fn() -> E) -> Result<(), String> {
    use crate::native::DeviceNativeHost;
    for (per_window, windows) in [(4u64, 8u64), (32, 64)] {
        let mut host = DeviceNativeHost::new(make(), 0);
        let started = std::time::Instant::now();
        for w in 0..windows {
            for p in 0..per_window {
                let kind = if (w + p) % 2 == 0 {
                    ConnectionKind::Wifi
                } else {
                    ConnectionKind::Cellular
                };
                host.observe_network(w * 16 + p * 15 / per_window, snapshot(kind, Some(true)));
            }
            host.advance_clock((w + 1) * 16);
        }
        let emitted = host.emitted_network_changes().len();
        for w in windows..2 * windows {
            host.advance_clock((w + 1) * 16);
        }
        let idle = host.emitted_network_changes().len() - emitted;
        println!(
            "device networkChanges law: callbacks={} windows={windows} emissions={emitted} idle={idle} elapsed={:?}",
            per_window * windows,
            started.elapsed()
        );
        if emitted as u64 != windows || idle != 0 {
            return Err(format!(
                "{} callbacks over {windows} windows emitted {emitted} items and {idle} in idle windows",
                per_window * windows
            ));
        }
    }
    Ok(())
}

#[test]
fn network_changes_cost_law_holds_at_two_sizes_eight_times_apart() {
    check_network_law(|| native::RealDeviceEdge::new(HostClockMode::HeadlessSessionClock, 0))
        .unwrap();
}

#[test]
fn seeded_uncoalesced_network_edge_breaks_the_cost_law() {
    let err = check_network_law(|| UncoalescedNetworkEdge {
        queue: Default::default(),
        destroyed: false,
    })
    .unwrap_err();
    assert!(err.contains("idle windows"), "{err}");
}
