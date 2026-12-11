use super::*;
use crate::events::{
    decode_key, decode_motion, decode_pad_axes, decode_world_key, JOYSTICK_SOURCE_BITS,
};

struct Pointer(i32, f32, f32);

impl Pointer {
    fn pointer_id(&self) -> i32 {
        self.0
    }

    fn x(&self) -> f32 {
        self.1
    }

    fn y(&self) -> f32 {
        self.2
    }
}

struct Moment {
    at_ns: i64,
    pointers: Vec<Pointer>,
}

impl Moment {
    fn event_time(&self) -> i64 {
        self.at_ns
    }

    fn pointers(&self) -> impl Iterator<Item = &Pointer> {
        self.pointers.iter()
    }
}

struct Motion {
    action: i32,
    index: usize,
    flags: u32,
    history: Vec<Moment>,
    current: Moment,
}

struct Flags(u32);

impl Flags {
    fn cancelled(&self) -> bool {
        self.0 & 0x20 != 0
    }
}

impl Motion {
    fn action(&self) -> impl Into<i32> {
        self.action
    }

    fn pointer_index(&self) -> usize {
        self.index
    }

    fn flags(&self) -> Flags {
        Flags(self.flags)
    }

    fn history(&self) -> impl Iterator<Item = &Moment> {
        self.history.iter()
    }

    fn event_time(&self) -> i64 {
        self.current.event_time()
    }

    fn pointers(&self) -> impl Iterator<Item = &Pointer> {
        self.current.pointers()
    }
}

#[derive(Clone, Copy)]
struct Key {
    source: i32,
    action: i32,
    device_id: i32,
    key_code: i32,
    scan_code: i32,
    repeat_count: i32,
    event_time: i64,
    flags: u32,
}

impl Key {
    fn source(&self) -> impl Into<i32> {
        self.source
    }

    fn action(&self) -> impl Into<i32> {
        self.action
    }

    fn device_id(&self) -> i32 {
        self.device_id
    }

    fn key_code(&self) -> impl Into<i32> {
        self.key_code
    }

    fn scan_code(&self) -> i32 {
        self.scan_code
    }

    fn repeat_count(&self) -> i32 {
        self.repeat_count
    }

    fn event_time(&self) -> i64 {
        self.event_time
    }

    fn flags(&self) -> Flags {
        Flags(self.flags)
    }
}

fn key_event() -> Key {
    Key {
        source: 0x0101,
        action: 0,
        device_id: 19,
        key_code: 29,
        scan_code: 71,
        repeat_count: 0,
        event_time: 8,
        flags: 0,
    }
}

fn motion_event() -> Motion {
    Motion {
        action: 0,
        index: 0,
        flags: 0,
        history: Vec::new(),
        current: Moment {
            at_ns: 8,
            pointers: vec![Pointer(17, 12.5, 43.25)],
        },
    }
}

fn claims_test_key(code: i32) -> bool {
    code == 29
}

pub(super) fn touch(post: impl FnMut(MotionInput) -> bool) -> bool {
    decode_motion!(motion_event(), post)
}

pub(super) fn key(post: impl FnOnce(Input) -> bool) -> bool {
    decode_key!(key_event(), claims_test_key, post)
}

#[test]
fn seeded_swapped_coordinates_and_missing_scan_code_fail_by_native_name() {
    let motion = event_case("nativeTouch", |main| {
        let mut event = motion_event();
        event.current.pointers[0] = Pointer(17, 43.25, 12.5);
        decode_motion!(event, |motion| main.post_motion(motion))
    })
    .unwrap_err();
    assert_eq!(motion, "nativeTouch delivered [Pointer(PointerSample { id: 17, phase: Down, at_ns: 8, x_px: 43.25, y_px: 12.5, density: 1.0, primary: true })]");
    let key = event_case("nativeKey", |main| {
        let event = Key {
            scan_code: 0,
            ..key_event()
        };
        decode_key!(event, claims_test_key, |input| main.input(input))
    })
    .unwrap_err();
    assert_eq!(key, "nativeKey delivered [Key(KeySample { device: 19, code: 29, scan_code: 0, phase: Down, at_ns: 8, repeat_count: 0 })]");
}

#[test]
fn motion_fields_are_read_from_each_historical_and_current_pointer() {
    let event = Motion {
        action: 6,
        index: 1,
        flags: 0,
        history: vec![Moment {
            at_ns: 4_000_000_003,
            pointers: vec![Pointer(29, 1.5, 2.5), Pointer(17, 6.25, 7.5)],
        }],
        current: Moment {
            at_ns: 4_000_000_007,
            pointers: vec![Pointer(17, 12.5, 43.25), Pointer(29, 8.5, 9.75)],
        },
    };
    let mut records = Vec::new();
    assert!(decode_motion!(event, |motion| {
        collect_motion(motion, &mut records);
        true
    }));
    assert_eq!(
        records,
        [
            Input::Pointer(PointerSample {
                id: 29,
                phase: Phase::Move,
                at_ns: 4_000_000_003,
                x_px: 1.5,
                y_px: 2.5,
                density: 1.0,
                primary: false,
            }),
            Input::Pointer(PointerSample {
                id: 17,
                phase: Phase::Move,
                at_ns: 4_000_000_003,
                x_px: 6.25,
                y_px: 7.5,
                density: 1.0,
                primary: false,
            }),
            Input::Pointer(PointerSample {
                id: 29,
                phase: Phase::Up,
                at_ns: 4_000_000_007,
                x_px: 8.5,
                y_px: 9.75,
                density: 1.0,
                primary: false,
            }),
        ]
    );
}

fn canceled_pointer_up_contract(mutate: impl FnOnce(&mut Motion)) -> Result<(), String> {
    let (surface, mut frame) = focused();
    let post = |motion| surface.main.post_motion(motion);
    assert!(touch(post));
    let pair = |action, flags, time| Motion {
        action,
        index: 1,
        flags,
        history: Vec::new(),
        current: Moment {
            at_ns: time,
            pointers: vec![Pointer(17, 12.5, 43.25), Pointer(29, 1.5, 2.5)],
        },
    };
    assert!(decode_motion!(pair(5, 0, 9), post));
    let mut canceled = pair(6, 0x20, 10);
    mutate(&mut canceled);
    assert!(decode_motion!(canceled, post));
    let mut records = frame.drain().inputs;
    let last = records.pop_back();
    let second = PointerSample {
        id: 29,
        phase: Phase::Cancel,
        at_ns: 10,
        x_px: 1.5,
        y_px: 2.5,
        density: 1.0,
        primary: false,
    };
    if last != Some(Input::Pointer(second)) {
        return Err(format!("expected indexed cancellation, got {last:?}"));
    }
    let Input::Pointer(first) = motion_sample() else {
        unreachable!()
    };
    assert_eq!(
        records,
        [
            Input::Pointer(first),
            Input::Pointer(PointerSample {
                phase: Phase::Down,
                at_ns: 9,
                ..second
            }),
        ]
    );
    let remaining = |action, time| {
        let mut event = motion_event();
        event.action = action;
        event.current.at_ns = time;
        event
    };
    assert!(!decode_motion!(pair(6, 0, 11), post));
    assert!(decode_motion!(remaining(2, 12), post));
    assert!(decode_motion!(remaining(1, 13), post));
    assert_eq!(
        frame.drain().inputs,
        [
            Input::Pointer(PointerSample {
                phase: Phase::Move,
                at_ns: 12,
                primary: false,
                ..first
            }),
            Input::Pointer(PointerSample {
                phase: Phase::Up,
                at_ns: 13,
                primary: false,
                ..first
            }),
        ]
    );
    Ok(())
}

#[test]
fn canceled_pointer_up_releases_only_the_indexed_contact() {
    canceled_pointer_up_contract(|_| {}).unwrap();
}

#[test]
fn canceled_action_up_releases_the_single_contact_as_a_cancel() {
    let (surface, mut frame) = focused();
    let post = |motion| surface.main.post_motion(motion);
    assert!(touch(post));
    let mut event = motion_event();
    event.action = 1;
    event.flags = 0x20;
    event.current.at_ns = 9;
    assert!(decode_motion!(event, post));
    let Input::Pointer(down) = motion_sample() else {
        unreachable!()
    };
    assert_eq!(
        frame.drain().inputs,
        [
            Input::Pointer(down),
            Input::Pointer(PointerSample {
                phase: Phase::Cancel,
                at_ns: 9,
                primary: false,
                ..down
            }),
        ]
    );
}

#[test]
fn seeded_missing_motion_index_selects_the_wrong_pointer() {
    let reason = canceled_pointer_up_contract(|event| event.index = 0).unwrap_err();
    assert!(reason.contains("id: 17, phase: Cancel"), "{reason}");
}

#[test]
fn seeded_dropped_motion_flags_emit_a_release_instead_of_cancel() {
    let reason = canceled_pointer_up_contract(|event| event.flags = 0).unwrap_err();
    assert!(reason.contains("id: 29, phase: Up"), "{reason}");
}

#[test]
fn unclaimed_system_keys_do_not_reserve_or_publish_a_hold() {
    let (surface, mut frame) = focused();
    let post = |input| surface.main.input(input);
    for (code, name) in [
        (24, "KEYCODE_VOLUME_UP"),
        (25, "KEYCODE_VOLUME_DOWN"),
        (26, "KEYCODE_POWER"),
    ] {
        assert!(
            !decode_key!(
                Key {
                    key_code: code,
                    ..key_event()
                },
                claims_test_key,
                post
            ),
            "{name} must fall through to Android"
        );
    }
    assert!(frame.drain().inputs.is_empty());
    assert!(key(post), "unclaimed keys reserved the shared scan code");
    assert_eq!(frame.drain().inputs, [key_sample()]);
}

fn keyboard_left_contract(controller_source: impl Fn(i32) -> i32) -> Result<(), i32> {
    const KEYCODE_DPAD_LEFT: i32 = 21;
    let (surface, mut frame) = focused();
    let post = |input| surface.main.input(input);
    let left = Key {
        key_code: KEYCODE_DPAD_LEFT,
        ..key_event()
    };
    let claims_left = |code| code == KEYCODE_DPAD_LEFT;
    for source in [0x0401, 0x0201, 0x0100_0010, 0x0501] {
        if decode_key!(
            Key {
                source: controller_source(source),
                ..left
            },
            claims_left,
            post
        ) {
            return Err(source);
        }
    }
    assert!(frame.drain().inputs.is_empty());
    assert!(decode_key!(left, claims_left, post));
    let Input::Key(base) = key_sample() else {
        unreachable!()
    };
    assert_eq!(
        frame.drain().inputs,
        [Input::Key(KeySample {
            code: KEYCODE_DPAD_LEFT,
            ..base
        })]
    );
    assert!(!decode_key!(
        Key {
            source: 0x0401,
            action: 1,
            ..left
        },
        claims_left,
        post
    ));
    assert!(frame.drain().inputs.is_empty());
    assert!(decode_key!(Key { action: 1, ..left }, claims_left, post));
    assert_eq!(
        frame.drain().inputs,
        [Input::Key(KeySample {
            phase: Phase::Up,
            code: KEYCODE_DPAD_LEFT,
            ..base
        })]
    );
    Ok(())
}

#[test]
fn keyboard_left_is_admitted_and_controller_left_falls_through() {
    keyboard_left_contract(|source| source).unwrap();
}

#[test]
fn seeded_controller_left_mislabeled_as_keyboard_enters_the_queue() {
    let source = keyboard_left_contract(|_| 0x0101).unwrap_err();
    assert_eq!(source, 0x0401);
    println!("controller source {source:#x} admitted Left");
}

fn canceled_key_contract(flags: u32) -> Result<(), String> {
    let (surface, mut frame) = focused();
    let post = |input| surface.main.input(input);
    assert!(key(post));
    let cancel = Key {
        action: 1,
        event_time: 9,
        flags,
        ..key_event()
    };
    assert!(!decode_key!(
        Key {
            device_id: 20,
            ..cancel
        },
        claims_test_key,
        post
    ));
    assert!(!decode_key!(
        Key {
            key_code: 160,
            ..cancel
        },
        claims_test_key,
        post
    ));
    assert!(decode_key!(cancel, claims_test_key, post));
    assert!(
        !decode_key!(cancel, claims_test_key, post),
        "canceled key is still held"
    );
    assert!(key(post));

    let Input::Key(down) = key_sample() else {
        unreachable!()
    };
    let actual = frame.drain().inputs;
    let expected = [
        Input::Key(down),
        Input::Key(KeySample {
            phase: Phase::Cancel,
            at_ns: 9,
            ..down
        }),
        Input::Key(down),
    ];
    (actual == expected)
        .then_some(())
        .ok_or_else(|| format!("canceled key delivered {actual:?}"))
}

#[test]
fn canceled_key_up_is_a_cancel_and_releases_only_the_matching_hold() {
    canceled_key_contract(0x20).unwrap();
}

#[test]
fn seeded_dropped_key_flags_deliver_up_instead_of_cancel() {
    let reason = canceled_key_contract(0).unwrap_err();
    println!("{reason}");
    assert!(reason.contains("phase: Up, at_ns: 9"), "{reason}");
}

#[test]
fn an_unclaimed_numpad_enter_cannot_release_the_admitted_enter() {
    let (surface, mut frame) = focused();
    let post = |input| surface.main.input(input);
    let claims_enter = |code| code == 66;
    for (time, action, code, accepted) in [
        (8, 0, 160, false),
        (9, 0, 66, true),
        (10, 1, 160, false),
        (11, 1, 66, true),
    ] {
        let event = Key {
            action,
            key_code: code,
            event_time: time,
            ..key_event()
        };
        assert_eq!(
            decode_key!(event, claims_enter, post),
            accepted,
            "action {action} for key {code}"
        );
    }
    let Input::Key(base) = key_sample() else {
        unreachable!()
    };
    assert_eq!(
        frame.drain().inputs,
        [
            Input::Key(KeySample {
                code: 66,
                at_ns: 9,
                ..base
            }),
            Input::Key(KeySample {
                code: 66,
                at_ns: 11,
                phase: Phase::Up,
                ..base
            }),
        ]
    );
}

#[test]
fn repeat_requires_the_admitted_code_on_the_same_scan_code() {
    let (surface, mut frame) = focused();
    let post = |input| surface.main.input(input);
    assert!(key(post));
    for (code, accepted) in [(160, false), (29, true)] {
        let event = Key {
            key_code: code,
            repeat_count: 1,
            ..key_event()
        };
        assert_eq!(decode_key!(event, claims_test_key, post), accepted);
    }
    assert_eq!(frame.drain().inputs, [key_sample()]);
}

#[test]
fn key_fields_preserve_the_native_repeat_count_and_nanosecond_timestamp() {
    let event = Key {
        repeat_count: 13,
        event_time: 4_000_000_011,
        ..key_event()
    };
    assert!(decode_key!(event, claims_test_key, |input| {
        assert_eq!(
            input,
            Input::Key(KeySample {
                device: 19,
                code: 29,
                scan_code: 71,
                phase: Phase::Down,
                at_ns: 4_000_000_011,
                repeat_count: 13,
            })
        );
        true
    }));
}

#[test]
fn a_refused_initial_down_cannot_claim_a_repeat_after_draining() {
    let (surface, mut frame) = focused();
    let post = |input| surface.main.input(input);
    let filled: Vec<_> = (0..(INPUT_CAPACITY / 2) as i32)
        .map(|id| {
            Input::Pointer(PointerSample {
                id,
                phase: Phase::Down,
                at_ns: 7,
                x_px: 2.0,
                y_px: 3.0,
                density: 1.0,
                primary: false,
            })
        })
        .collect();
    for &input in &filled {
        assert!(post(input));
    }
    assert!(
        !key(post),
        "the ring admitted a down without room for release"
    );
    assert_eq!(frame.drain().inputs, filled);

    let repeat = Key {
        repeat_count: 3,
        event_time: 9,
        ..key_event()
    };
    assert!(
        !decode_key!(repeat, claims_test_key, post),
        "a repeat was admitted as a fresh down"
    );
    let up = Key {
        action: 1,
        event_time: 10,
        ..key_event()
    };
    assert!(!decode_key!(up, claims_test_key, post));
    assert!(frame.drain().inputs.is_empty());
    assert!(
        key(post),
        "the ring still refused a fresh down after draining"
    );
    assert_eq!(frame.drain().inputs, [key_sample()]);
}

fn pointer(id: i32, phase: Phase, x_px: f32) -> Input {
    Input::Pointer(PointerSample {
        id,
        phase,
        at_ns: 10,
        x_px,
        y_px: 4.0,
        density: 1.0,
        primary: false,
    })
}

fn full_motion_moment(
    historical: bool,
    mutate: impl FnOnce(&MainHandle<u32>, Motion) -> bool,
) -> Result<(), &'static str> {
    let (surface, mut frame) = focused();
    let main = &surface.main;
    frame.drain();
    assert!(main.input(pointer(0, Phase::Down, 1.0)));
    assert!(main.input(pointer(1, Phase::Down, 2.0)));
    assert!(main.input(pointer(2, Phase::Down, 3.0)));
    assert!(main.input(pointer(2, Phase::Move, 4.0)));
    assert!(main.input(pointer(2, Phase::Up, 5.0)));
    for _ in 0..28 {
        assert!(main.input(pointer(2, Phase::Down, 3.0)));
        assert!(main.input(pointer(2, Phase::Up, 5.0)));
    }
    let sample = Moment {
        at_ns: 20,
        pointers: vec![Pointer(0, 7.0, 4.0), Pointer(1, 8.0, 4.0)],
    };
    let event = if historical {
        Motion {
            action: 2,
            index: 0,
            flags: 0,
            history: vec![sample],
            current: Moment {
                at_ns: 21,
                pointers: vec![Pointer(32, 1.0, 1.0)],
            },
        }
    } else {
        Motion {
            action: 2,
            index: 0,
            flags: 0,
            history: vec![],
            current: sample,
        }
    };
    let accepted = mutate(main, event);
    for id in 0..2 {
        assert!(main.input(pointer(id, Phase::Up, f32::NAN)));
    }
    let batch = frame.drain();
    let releases = [pointer(0, Phase::Up, 1.0), pointer(1, Phase::Up, 2.0)];
    if accepted || batch.inputs.len() != 63 || !batch.inputs.iter().skip(61).copied().eq(releases) {
        return Err("a capacity refusal changed part of the motion moment");
    }
    Ok(())
}

#[test]
fn current_and_historical_moves_are_refused_whole_with_one_slot_left() {
    for historical in [false, true] {
        full_motion_moment(historical, |main, event| {
            decode_motion!(event, |motion| main.post_motion(motion))
        })
        .unwrap();
    }
}

#[test]
fn seeded_splitting_a_motion_moment_spends_the_last_slot_on_one_finger() {
    for historical in [false, true] {
        let refusal = full_motion_moment(historical, |main, event| {
            decode_motion!(event, |motion| match motion {
                MotionInput::Moves(samples) =>
                    samples.into_iter().fold(false, |accepted, sample| {
                        main.input(Input::Pointer(sample)) | accepted
                    }),
                motion => main.post_motion(motion),
            })
        });
        assert_eq!(
            refusal,
            Err("a capacity refusal changed part of the motion moment")
        );
    }
}

fn nonfinite_move_moment(
    post: impl Fn(&MainHandle<u32>, MotionInput) -> bool,
) -> Result<(), &'static str> {
    let (surface, mut frame) = focused();
    let main = &surface.main;
    for (id, x) in [(0, 3.0), (1, 5.0)] {
        assert!(main.input(pointer(id, Phase::Down, x)));
    }
    frame.drain();
    let event = Motion {
        action: 2,
        index: 0,
        flags: 0,
        history: vec![],
        current: Moment {
            at_ns: 20,
            pointers: vec![Pointer(0, 90.0, 4.0), Pointer(1, f32::NAN, 4.0)],
        },
    };
    let accepted = decode_motion!(event, |motion| post(main, motion));
    let moves = frame.drain();
    for id in 0..2 {
        assert!(main.input(pointer(id, Phase::Up, f32::NAN)));
    }
    let released = frame.drain();
    if accepted
        || !moves.inputs.is_empty()
        || released.inputs != [pointer(0, Phase::Up, 3.0), pointer(1, Phase::Up, 5.0)]
    {
        return Err("a nonfinite pointer changed part of the motion moment");
    }
    Ok(())
}

#[test]
fn one_nonfinite_held_pointer_refuses_the_whole_move_moment() {
    nonfinite_move_moment(MainHandle::post_motion).unwrap();
}

#[test]
fn seeded_filtering_the_nonfinite_pointer_tears_the_move_moment() {
    let result = nonfinite_move_moment(|main, motion| {
        let MotionInput::Moves(mut samples) = motion else {
            unreachable!();
        };
        samples.retain(|sample| sample.x_px.is_finite());
        main.post_motion(MotionInput::Moves(samples))
    });
    assert_eq!(
        result,
        Err("a nonfinite pointer changed part of the motion moment")
    );
}

fn malformed_fresh_down(fresh: bool, held_count: i32, id: i32, x: f32) -> Result<(), &'static str> {
    let (surface, mut frame) = focused();
    let main = &surface.main;
    let held = (8 - held_count..8).map(|id| pointer(id, Phase::Down, 18.0));
    for input in held.clone() {
        assert!(main.input(input));
    }
    assert!(frame.drain().inputs.into_iter().eq(held));

    let (wake, signaled) = std::sync::mpsc::channel();
    frame.register_wake(Arc::new(move || wake.send(()).unwrap()));
    assert!(signaled.try_recv().is_err());
    let event = Motion {
        action: 0,
        index: 0,
        flags: 0,
        history: vec![],
        current: Moment {
            at_ns: 20,
            pointers: vec![Pointer(id, x, 4.0)],
        },
    };
    let started = std::time::Instant::now();
    assert!(!decode_motion!(event, |motion| match motion {
        MotionInput::Sample(Input::Pointer(sample), _) if !fresh => {
            main.input(Input::Pointer(PointerSample {
                primary: false,
                ..sample
            }))
        }
        motion => main.post_motion(motion),
    }));
    if frame.drain().inputs != [Input::Cancel { at_ns: 20 }] {
        return Err("a malformed fresh down left the previous pointer held");
    }
    assert_eq!(signaled.try_recv(), Ok(()));
    assert!(signaled.try_recv().is_err());
    println!(
        "{held_count} held pointers, malformed pointer {id}: one cancellation in {:?}",
        started.elapsed()
    );
    for id in 8 - held_count..=8 {
        assert!(!main.input(pointer(id, Phase::Up, 18.0)));
    }
    Ok(())
}

#[test]
fn malformed_fresh_down_refuses_the_sample_and_cancels_the_previous_pointer() {
    for held_count in [1, 8] {
        for (id, x) in [(8, f32::NAN), (32, 18.0), (-1, 18.0)] {
            malformed_fresh_down(true, held_count, id, x).unwrap();
        }
    }
}

#[test]
fn seeded_treating_a_malformed_fresh_down_as_secondary_leaves_the_previous_hold() {
    for held_count in [1, 8] {
        for (id, x) in [(8, f32::NAN), (32, 18.0), (-1, 18.0)] {
            assert_eq!(
                malformed_fresh_down(false, held_count, id, x),
                Err("a malformed fresh down left the previous pointer held")
            );
        }
    }
}

#[test]
fn primary_down_ignores_the_encoded_index_and_empty_down_cancels() {
    for (pointers, expected) in [(vec![Pointer(8, 3.0, 4.0)], true), (vec![], false)] {
        let (surface, mut frame) = focused();
        let main = &surface.main;
        assert!(main.input(pointer(7, Phase::Down, 18.0)));
        assert_eq!(frame.drain().inputs.len(), 1);
        let event = Motion {
            action: 0,
            index: 1,
            flags: 0,
            history: vec![],
            current: Moment {
                at_ns: 20,
                pointers,
            },
        };
        let admitted = decode_motion!(event, |motion| main.post_motion(motion));
        let mut inputs = frame.drain().inputs;
        assert_eq!(inputs.pop_front(), Some(Input::Cancel { at_ns: 20 }));
        assert_eq!(admitted, expected);
        if expected {
            assert!(matches!(inputs.pop_front(), Some(Input::Pointer(sample))
                if sample.id == 8 && sample.phase == Phase::Down && sample.at_ns == 20));
        }
        assert!(inputs.is_empty());
        assert!(!main.input(pointer(7, Phase::Up, 18.0)));
    }
}

fn held_key_repeat(
    retained: usize,
    after_repeat: impl FnOnce(&MainHandle<u32>),
) -> Result<(), usize> {
    let (surface, mut frame) = focused();
    let main = &surface.main;
    let post = |repeat_count| {
        decode_key!(
            Key {
                repeat_count,
                ..key_event()
            },
            claims_test_key,
            |input| main.input(input)
        )
    };
    assert!(post(0));
    frame.drain();
    let expected = (0..retained as u64)
        .map(|offset| StampedLifecycle {
            edge: Lifecycle::Thermal(1),
            at_ns: 900 + offset,
            input_ns: (900 + offset) / 10,
        })
        .collect::<VecDeque<_>>();
    for edge in &expected {
        assert!(main.lifecycle(edge.edge, edge.at_ns, edge.input_ns));
    }
    let before_exchanges = main.snapshot_exchanges();
    let before_visits = crate::crossing::tests::pending_lifecycle_visits(main);
    let started = std::time::Instant::now();
    assert!(post(3));
    after_repeat(main);
    let exchanges = main.snapshot_exchanges() - before_exchanges;
    let visits = crate::crossing::tests::pending_lifecycle_visits(main) - before_visits;
    println!("{retained} pending thermal edges: repeat used {exchanges} exchanges and {visits} applications in {:?}", started.elapsed());
    assert_eq!(visits, 0);
    let batch = frame.drain();
    assert!(batch.inputs.is_empty());
    assert_eq!(batch.lifecycle, expected);
    (exchanges == 0).then_some(()).ok_or(exchanges)
}

#[test]
fn a_held_key_repeat_exchanges_no_snapshot() {
    for retained in [1, 8] {
        held_key_repeat(retained, |_| {}).unwrap();
    }
}

#[test]
fn seeded_publishing_a_held_key_repeat_exchanges_an_unchanged_snapshot() {
    for retained in [1, 8] {
        assert_eq!(
            held_key_repeat(retained, crate::crossing::tests::exchange_unchanged),
            Err(1)
        );
    }
}

#[test]
fn pending_focus_loss_refuses_a_repeat_even_when_focus_returns() {
    let (surface, mut frame) = focused();
    let main = &surface.main;
    let post = |repeat_count| {
        decode_key!(
            Key {
                repeat_count,
                ..key_event()
            },
            claims_test_key,
            |input| main.input(input)
        )
    };
    assert!(post(0));
    frame.drain();
    assert!(main.lifecycle(Lifecycle::Pause, 900, 90));
    assert!(main.lifecycle(Lifecycle::Resume, 910, 91));
    let before = main.snapshot_exchanges();
    assert!(!post(3));
    assert_eq!(main.snapshot_exchanges(), before);
    let batch = frame.drain();
    assert_eq!(
        batch.lifecycle,
        [
            StampedLifecycle {
                edge: Lifecycle::Pause,
                at_ns: 900,
                input_ns: 90,
            },
            StampedLifecycle {
                edge: Lifecycle::Resume,
                at_ns: 910,
                input_ns: 91,
            },
        ]
    );
    assert_eq!(
        batch.inputs,
        [
            Input::Focus {
                focused: false,
                at_ns: 90,
                wall_ns: 900,
            },
            Input::Focus {
                focused: true,
                at_ns: 91,
                wall_ns: 910,
            }
        ]
    );
    assert!(!post(3));
    assert!(post(0));
}

#[test]
fn each_accepted_multi_pointer_moment_exchanges_once_in_pointer_order() {
    use crate::crossing::tests::motion_work;

    for count in [4, 32] {
        let (surface, mut frame) = focused();
        let main = &surface.main;
        frame.drain();
        let sample = |id, phase, at_ns| PointerSample {
            id,
            phase,
            at_ns,
            x_px: id as f32 + at_ns as f32,
            y_px: 4.0,
            density: 1.0,
            primary: false,
        };
        for id in 0..count {
            assert!(main.input(Input::Pointer(sample(id, Phase::Down, 10))));
        }
        frame.drain();
        let exchanges_before = main.snapshot_exchanges();
        let [indices_before, projections_before, coalesces_before] = motion_work(main);
        let started = std::time::Instant::now();
        for at_ns in [20, 30] {
            let pointers = (0..count).rev().map(|id| {
                let point = sample(id, Phase::Move, at_ns);
                (id, point.x_px, point.y_px)
            });
            assert!(motion(MotionAction::MOVE, at_ns, pointers, |moment| main
                .post_motion(moment)));
        }
        let exchanges = main.snapshot_exchanges() - exchanges_before;
        let [indices, projections, coalesces] = motion_work(main);
        let work = [
            indices - indices_before,
            projections - projections_before,
            coalesces - coalesces_before,
        ];
        println!(
            "{count} pointers across two moments: {exchanges} exchanges and {work:?} index, projection and coalescing checks in {:?}",
            started.elapsed()
        );
        let count = count as usize;
        assert_eq!(work, [6 * count, 2 * count, count]);
        assert_eq!(exchanges, 2);
        let expected = (0..count as i32)
            .rev()
            .map(|id| Input::Pointer(sample(id, Phase::Move, 30)));
        assert!(frame.drain().inputs.into_iter().eq(expected));
    }
}

/// Pointers 7, 9 and 11 are held at (10, 20), (50, 60) and (90, 100). Android
/// cancels the gesture with 7 at (30, 40), 9 at a nonfinite position and no
/// sample for 11. `post` is the crossing's motion entry.
fn action_cancel_contract(
    post: impl Fn(&MainHandle<u32>, MotionInput) -> bool,
) -> Result<(), Vec<Input>> {
    let (surface, mut frame) = focused();
    let main = &surface.main;
    let held = [(7, 10.0, 20.0), (9, 50.0, 60.0), (11, 90.0, 100.0)];
    let down = |action, index: usize, at_ns| Motion {
        action,
        index,
        flags: 0,
        history: Vec::new(),
        current: Moment {
            at_ns,
            pointers: held[..=index]
                .iter()
                .map(|&(id, x, y)| Pointer(id, x, y))
                .collect(),
        },
    };
    assert!(decode_motion!(down(0, 0, 10), |m| post(main, m)));
    assert!(decode_motion!(down(5, 1, 11), |m| post(main, m)));
    assert!(decode_motion!(down(5, 2, 12), |m| post(main, m)));
    assert_eq!(frame.drain().inputs.len(), 3);
    let cancel = Motion {
        action: 3,
        index: 0,
        flags: 0,
        history: Vec::new(),
        current: Moment {
            at_ns: 20,
            pointers: vec![Pointer(7, 30.0, 40.0), Pointer(9, f32::NAN, 60.5)],
        },
    };
    assert!(decode_motion!(cancel, |m| post(main, m)));
    let canceled = |id, x_px, y_px| {
        Input::Pointer(PointerSample {
            id,
            phase: Phase::Cancel,
            at_ns: 20,
            x_px,
            y_px,
            density: 1.0,
            primary: false,
        })
    };
    let expected = [
        canceled(7, 30.0, 40.0),
        canceled(9, 50.0, 60.0),
        Input::Cancel { at_ns: 20 },
    ];
    let actual = Vec::from(frame.drain().inputs);
    (actual == expected).then_some(()).ok_or(actual)
}

#[test]
fn action_cancel_carries_valid_samples_and_falls_back_only_without_one() {
    action_cancel_contract(MainHandle::post_motion).unwrap();
}

#[test]
fn seeded_action_cancel_without_its_samples_drops_the_valid_coordinates() {
    let dropped = action_cancel_contract(|main, motion| match motion {
        MotionInput::Cancel { at_ns, .. } => {
            main.post_motion(MotionInput::Sample(Input::Cancel { at_ns }, false))
        }
        motion => main.post_motion(motion),
    });
    assert_eq!(dropped, Err(vec![Input::Cancel { at_ns: 20 }]));
}

#[test]
fn seeded_action_cancel_releasing_only_carried_contacts_keeps_one_held() {
    let kept = action_cancel_contract(|main, motion| match motion {
        MotionInput::Cancel { samples, .. } => samples.into_iter().fold(false, |posted, sample| {
            main.input(Input::Pointer(sample)) | posted
        }),
        motion => main.post_motion(motion),
    })
    .unwrap_err();
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert!(!kept.contains(&Input::Cancel { at_ns: 20 }));
}

#[test]
fn world_surface_decodes_gamepad_buttons_and_joystick_axes_while_ui_filter_stays_intact() {
    const AKEYCODE_BUTTON_A: i32 = 96;
    const AINPUT_SOURCE_GAMEPAD: i32 = 0x0401;
    let (surface, mut frame) = focused();
    let post = |input| surface.main.input(input);
    let pad_a = Key {
        source: AINPUT_SOURCE_GAMEPAD,
        key_code: AKEYCODE_BUTTON_A,
        action: 0,
        ..key_event()
    };

    // Non-world UI key decoder continues to filter controller sources.
    assert!(!decode_key!(pad_a, claims_test_key, post));
    assert!(frame.drain().inputs.is_empty());

    // Mounted world surface decodes controller key into Input::PadButton(South, down=true).
    assert!(decode_world_key!(pad_a, true, claims_test_key, post));
    assert_eq!(
        frame.drain().inputs,
        [Input::PadButton(crate::PadButtonSample {
            device: 19,
            button: 0,
            down: true,
            at_ns: 8,
        })]
    );

    // Joystick motion axes decode to canonical PadAxis samples; non-joystick sources are ignored.
    assert!(!decode_pad_axes(0x1002, true, 19, 10, |_| 1.0, post));
    assert!(frame.drain().inputs.is_empty());

    assert!(decode_pad_axes(
        JOYSTICK_SOURCE_BITS | 0x10,
        true,
        19,
        12,
        |axis| match axis {
            0 => 0.75,
            1 => -0.5,
            _ => 0.0,
        },
        post,
    ));
    let drained = frame.drain().inputs;
    assert_eq!(drained.len(), 6);
    assert_eq!(
        drained[0],
        Input::PadAxis(crate::PadAxisSample {
            device: 19,
            axis: 0,
            value: 0.75,
            at_ns: 12,
        })
    );
    assert_eq!(
        drained[1],
        Input::PadAxis(crate::PadAxisSample {
            device: 19,
            axis: 1,
            value: -0.5,
            at_ns: 12,
        })
    );
}

fn buffered_controller_samples(stale_device_present: bool) -> Vec<Input> {
    let (surface, mut frame) = focused();
    let post = |input| surface.main.input(input);
    let key = Key {
        source: 0x0401,
        key_code: 96,
        ..key_event()
    };
    let motion = |present| decode_pad_axes(JOYSTICK_SOURCE_BITS, present, 19, 9, |_| 1.0, post);
    assert!(motion(true));
    let removed = Input::PadRemoved {
        device: 19,
        at_ns: 10,
    };
    assert!(post(removed));
    frame.drain();

    // The dispatcher can deliver buffered samples after the removal callback.
    motion(stale_device_present);
    decode_world_key!(key, stale_device_present, claims_test_key, post);
    let stale = frame.drain().inputs;
    assert!(decode_world_key!(key, true, claims_test_key, post));
    assert!(motion(true));
    let fresh = frame.drain().inputs;
    assert_eq!(fresh.len(), 7);
    assert!(matches!(fresh[0], Input::PadButton(s) if s.device == 19 && s.at_ns == 10));
    assert!(matches!(fresh[1], Input::PadAxis(s) if s.device == 19 && s.at_ns == 10));
    stale.into_iter().collect()
}

#[test]
fn buffered_samples_cannot_rejoin_a_controller_until_android_sees_it_again() {
    assert!(buffered_controller_samples(false).is_empty());
}

#[test]
fn seeded_trusting_disconnected_events_rearms_both_buttons_and_axes() {
    let stale = buffered_controller_samples(true);
    assert!(matches!(stale.first(), Some(Input::PadAxis(_))));
    assert!(matches!(stale.last(), Some(Input::PadButton(_))));
}

#[test]
fn android_haptic_inbox_is_fifo_bounded_and_notifies_once_per_batch() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let wakes = Arc::new(AtomicUsize::new(0));
    let w = Arc::clone(&wakes);
    let inbox = crate::HapticInbox::with_notify(Arc::new(move || {
        w.fetch_add(1, Ordering::Relaxed);
    }));
    let burst: Vec<crate::HapticCue> = (0..(crate::MAX_PENDING_HAPTICS + 10))
        .map(|i| crate::HapticCue {
            kind: (i % 7) as u8,
            intensity: 0.8,
            sharpness: 0.5,
        })
        .collect();
    assert_eq!(inbox.push_batch(&burst), crate::MAX_PENDING_HAPTICS);
    assert_eq!(wakes.load(Ordering::Relaxed), 1);

    let mut out = Vec::new();
    assert_eq!(inbox.drain_into(&mut out, 64), crate::MAX_PENDING_HAPTICS);
    assert_eq!(out[0].kind, 0);
    assert_eq!(out[1].kind, 1);
    assert!(inbox.is_empty());
}
