use exact_game_core::{InputKind, Player, Tick};
use exact_game_input::*;
use std::panic::{catch_unwind, AssertUnwindSafe};

fn bindings() -> Bindings {
    Bindings::parse("p0 action jump Space\np0 action fire KeyF\np1 action jump GamepadSouth")
        .unwrap()
}
fn hub() -> Hub {
    let mut h = Hub::new(bindings());
    h.join(
        ConnectionId(0),
        Device::new(DeviceKind::Keyboard, "keys"),
        Some(Player(0)),
        Tick(0),
    )
    .unwrap();
    h.join(
        ConnectionId(1),
        Device::new(DeviceKind::Gamepad, "pad"),
        Some(Player(1)),
        Tick(0),
    )
    .unwrap();
    h
}
fn key(code: &str, down: bool) -> RawEvent {
    RawEvent::Key {
        code: code.into(),
        down,
    }
}

fn check_stale_raw_and_loss_refuse_before_mutation(seed: Option<HubFault>) {
    let mut h = hub();
    if let Some(f) = seed {
        h.inject_fault(f);
    }
    h.raw(ConnectionId(0), key("Space", true), Tick(10));
    assert!(
        catch_unwind(AssertUnwindSafe(|| h.raw(
            ConnectionId(0),
            key("Space", false),
            Tick(5)
        )))
        .is_err(),
        "stale raw accepted"
    );
    assert!(
        catch_unwind(AssertUnwindSafe(|| h.lost(ConnectionId(0), Tick(5)))).is_err(),
        "stale loss accepted"
    );
    assert_eq!(h.lost(ConnectionId(0), Tick(10)).len(), 1);
    assert!(h.lost(ConnectionId(0), Tick(10)).is_empty());
}

#[test]
fn stale_raw_and_loss_refuse_before_mutation() {
    check_stale_raw_and_loss_refuse_before_mutation(None);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_stale_raw_and_loss_refuse_before_mutation_is_refused() {
    assert!(
        catch_unwind(|| check_stale_raw_and_loss_refuse_before_mutation(Some(
            HubFault::AcceptPast
        )))
        .is_err()
    );
}

fn check_refused_lifecycle_does_not_move_clock(seed: Option<HubFault>) {
    let mut h = hub();
    if let Some(f) = seed {
        h.inject_fault(f);
    }
    assert!(h
        .join(
            ConnectionId(0),
            Device::new(DeviceKind::Keyboard, "keys"),
            None,
            Tick(99)
        )
        .is_err());
    h.reassign(ConnectionId(0), Some(Player(0)), Tick(1))
        .expect("refused join moved clock");
    assert!(h.leave(ConnectionId(9), Tick(99)).is_err());
    h.reassign(ConnectionId(0), Some(Player(0)), Tick(2))
        .expect("refused leave moved clock");
}

#[test]
fn refused_lifecycle_does_not_move_clock() {
    check_refused_lifecycle_does_not_move_clock(None);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_refused_lifecycle_does_not_move_clock_is_refused() {
    assert!(
        catch_unwind(|| check_refused_lifecycle_does_not_move_clock(Some(
            HubFault::RefusalMovesClock
        )))
        .is_err()
    );
}

fn check_rebind_keeps_unchanged_controls_and_players(seed: Option<HubFault>) {
    let mut h = hub();
    if let Some(f) = seed {
        h.inject_fault(f);
    }
    h.raw(ConnectionId(0), key("Space", true), Tick(1));
    h.raw(ConnectionId(0), key("KeyF", true), Tick(1));
    h.raw(
        ConnectionId(1),
        RawEvent::GamepadButton {
            button: GamepadButton::South,
            down: true,
        },
        Tick(1),
    );
    assert!(
        h.rebind(bindings(), Tick(2)).unwrap().is_empty(),
        "identical rebind released controls"
    );
    let b =
        Bindings::parse("p0 action jump KeyJ\np0 action fire KeyF\np1 action jump GamepadSouth")
            .unwrap();
    let out = h.rebind(b, Tick(3)).unwrap();
    assert_eq!(out.len(), 1, "unrelated binding released");
    assert_eq!(out[0].player, Player(0));
    assert_eq!(out[0].kind, InputKind::Released("jump".into()));
    assert_eq!(h.raw(ConnectionId(0), key("KeyF", false), Tick(4)).len(), 1);
}

#[test]
fn rebind_keeps_unchanged_controls_and_players() {
    check_rebind_keeps_unchanged_controls_and_players(None);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_rebind_keeps_unchanged_controls_and_players_is_refused() {
    assert!(
        catch_unwind(|| check_rebind_keeps_unchanged_controls_and_players(Some(
            HubFault::RebindAll
        )))
        .is_err()
    );
}

#[test]
fn axis_and_target_refusals_name_repairs() {
    assert!(
        AxisConfig::new(0.0, 1e37).is_err(),
        "overflowing scale accepted"
    );
    for s in ["jump#alt", "jump\nalt", " jump", "jump "] {
        let mut b = Bindings::new();
        let e = b
            .bind_action(Player(0), s, "Space")
            .expect_err("unprintable target accepted")
            .to_string();
        assert!(e.contains("use"), "target refusal lacks repair: {e}");
    }
    for v in [f32::MAX, -f32::MAX, 1.0 / 256.0, -1.0 / 256.0] {
        assert!(quantize(v).is_finite(), "finite quantization overflowed");
    }
}

fn check_quantization_matches_independent_bits(seed: Option<HubFault>) {
    for (v, bits) in [
        (1.0 / 256.0, 0x3b800000),
        (-1.0 / 256.0, 0xbb800000),
        (0.5, 0x3f000000),
        (0.0, 0),
    ] {
        assert_eq!(quantize(v).to_bits(), bits);
    }
    let mut b = Bindings::new();
    b.bind_axis(Player(0), "x", "GamepadLeftX", AxisConfig::default())
        .unwrap();
    let mut h = Hub::new(b);
    if let Some(f) = seed {
        h.inject_fault(f);
    }
    h.join(
        ConnectionId(0),
        Device::new(DeviceKind::Gamepad, "pad"),
        Some(Player(0)),
        Tick(0),
    )
    .unwrap();
    let out = h.raw(
        ConnectionId(0),
        RawEvent::GamepadAxis {
            axis: GamepadAxis::LeftX,
            value: 1.0 / 256.0,
        },
        Tick(1),
    );
    assert!(
        matches!(&out[..], [e] if matches!(e.kind, InputKind::Axis(_, [x, y]) if x.to_bits() == 0x3b800000 && y.to_bits() == 0))
    );
}

#[test]
fn quantization_matches_independent_bits() {
    check_quantization_matches_independent_bits(None);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_quantization_matches_independent_bits_is_refused() {
    assert!(
        catch_unwind(|| check_quantization_matches_independent_bits(Some(HubFault::WrongStep)))
            .is_err()
    );
}

#[cfg(debug_assertions)]
fn check_binding_work(seed: Option<HubFault>) {
    for n in [8, 64] {
        let controls: Vec<_> = (b'A'..=b'Z')
            .map(|c| format!("Key{}", c as char))
            .chain((0..10).map(|c| format!("Digit{c}")))
            .chain((1..=24).map(|c| format!("F{c}")))
            .chain(["Space", "Enter", "Tab", "Escape"].map(str::to_owned))
            .collect();
        let mut b = Bindings::new();
        for (i, c) in controls.iter().take(n).enumerate() {
            b.bind_action(Player(0), &format!("a{i}"), c).unwrap();
        }
        let mut h = Hub::new(b);
        if let Some(f) = seed {
            h.inject_fault(f);
        }
        h.join(
            ConnectionId(0),
            Device::keyboard("keys"),
            Some(Player(0)),
            Tick(0),
        )
        .unwrap();
        let before = h.binding_visits();
        assert_eq!(h.raw(ConnectionId(0), key("KeyA", true), Tick(1)).len(), 1);
        let visits = h.binding_visits() - before;
        eprintln!("binding law: controls={n}, visits={visits}, bound=1");
        assert!(visits <= 1, "translation visited unrelated bindings");
    }
}
#[cfg(debug_assertions)]
#[test]
fn raw_work_is_bounded_by_control_bindings() {
    check_binding_work(None);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_scan_of_all_bindings_is_refused() {
    assert!(catch_unwind(|| check_binding_work(Some(HubFault::ScanAll))).is_err());
}

#[test]
fn every_lifecycle_call_refuses_the_past_before_mutation() {
    for operation in 0..4 {
        let mut h = hub();
        h.raw(ConnectionId(0), key("Space", true), Tick(10));
        let result = match operation {
            0 => h.join(ConnectionId(2), Device::keyboard("keys"), None, Tick(9)),
            1 => h
                .reassign(ConnectionId(0), Some(Player(1)), Tick(9))
                .map(|_| ()),
            2 => h.leave(ConnectionId(0), Tick(9)).map(|_| ()),
            _ => h.rebind(bindings(), Tick(9)).map(|_| ()),
        };
        assert_eq!(result, Err(HubError::OutOfOrder(Tick(9), Tick(10))));
        assert_eq!(h.player_of(ConnectionId(0)), Some(Player(0)));
        assert_eq!(h.lost(ConnectionId(0), Tick(10)).len(), 1);
    }
}

#[test]
fn shared_target_tracks_each_control_without_releasing_other_holds() {
    for count in [8, 64] {
        let controls: Vec<_> = (b'A'..=b'Z')
            .map(|c| format!("Key{}", c as char))
            .chain((0..10).map(|c| format!("Digit{c}")))
            .chain((1..=24).map(|c| format!("F{c}")))
            .chain(["Space", "Enter", "Tab", "Escape"].map(str::to_owned))
            .take(count)
            .collect();
        let mut b = Bindings::new();
        for c in &controls {
            b.bind_action(Player(0), "shared", c).unwrap();
        }
        let mut h = Hub::new(b);
        h.join(
            ConnectionId(0),
            Device::keyboard("keys"),
            Some(Player(0)),
            Tick(0),
        )
        .unwrap();
        for (i, c) in controls.iter().enumerate() {
            assert_eq!(
                h.raw(ConnectionId(0), key(c, true), Tick(1)).len(),
                usize::from(i == 0)
            );
        }
        for (i, c) in controls.iter().enumerate() {
            assert_eq!(
                h.raw(ConnectionId(0), key(c, false), Tick(2)).len(),
                usize::from(i == count - 1)
            );
        }
        #[cfg(debug_assertions)]
        assert_eq!(h.binding_visits(), 2 * count);
    }
}

#[test]
fn shared_axis_selects_the_remaining_contribution() {
    let mut b = Bindings::new();
    for source in ["GamepadLeftX", "GamepadRightX"] {
        b.bind_axis(Player(0), "x", source, AxisConfig::default())
            .unwrap();
    }
    let mut h = Hub::new(b);
    h.join(
        ConnectionId(0),
        Device::gamepad("pad"),
        Some(Player(0)),
        Tick(0),
    )
    .unwrap();
    for (axis, value, expected) in [
        (GamepadAxis::LeftX, 0.5, Some(0.5)),
        (GamepadAxis::RightX, -0.25, None),
        (GamepadAxis::LeftX, 0.0, Some(-0.25)),
        (GamepadAxis::RightX, 0.0, Some(0.0)),
    ] {
        let events = h.raw(
            ConnectionId(0),
            RawEvent::GamepadAxis { axis, value },
            Tick(1),
        );
        if let Some(x) = expected {
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].kind, InputKind::Axis("x".into(), [x, 0.0]));
        } else {
            assert!(events.is_empty());
        }
    }
}

#[test]
fn gamepad_opt_in_follows_each_players_buttons_and_axes() {
    let mut rules = bindings();
    let player = Player(0);
    assert!(!rules.wants_gamepad(player));
    assert!(rules.wants_gamepad(Player(1)));
    rules
        .bind_axis(player, "look", POINTER_MOTION, AxisConfig::default())
        .unwrap();
    assert!(!rules.wants_gamepad(player));
    rules
        .bind_axis(player, "move", "GamepadLeftStick", AxisConfig::default())
        .unwrap();
    assert!(rules.wants_gamepad(player));
    rules.unbind_player(player);
    assert!(!rules.wants_gamepad(player));
}
