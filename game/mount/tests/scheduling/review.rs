use super::*;

#[cfg(exact_game_two_contacts)]
#[test]
fn hiding_with_a_full_mailbox_releases_both_contact_slots() {
    use exact_game_mount::{ContactEdge, UnsentKind};
    let mut h = Host::new();
    h.frame(clock(0, 0, P)).unwrap();
    let down = |h: &mut Host, slot| {
        h.handle.contact_input(
            HostTime(P),
            E::Key {
                code: 32,
                down: true,
            },
            slot,
            ContactEdge::Begin,
        )
    };
    down(&mut h, 0).unwrap();
    down(&mut h, 1).unwrap();
    while h.handle.pressure(Level::Nominal, Level::Nominal).is_ok() {}
    h.handle
        .visible(false, WallTime(P))
        .expect("hiding ends both held contacts");
    while h.handle.pressure(Level::Nominal, Level::Nominal).is_ok() {}
    assert!(h.handle.visible(true, WallTime(P)).is_err());
    assert_eq!(down(&mut h, 0).unwrap_err().kind, UnsentKind::Invalid);
    h.mount.turn(BOUND).unwrap();
    h.handle.visible(true, WallTime(P)).unwrap();
    down(&mut h, 0).unwrap();
    down(&mut h, 1).unwrap();
}

fn reply(d: Drawable, outcome: Presentation) -> Reply {
    Reply {
        submission: d.submission,
        generation: d.generation,
        body: ReplyBody::Presentation(outcome),
    }
}

#[test]
fn loss_settles_the_whole_batch_then_carries_only_unanswered_stamps() {
    let mut h = Host::new();
    h.frame(clock(0, 0, P)).unwrap();
    h.presented(h.drawable.unwrap(), HostTime(1));
    h.post(P, "set 1").unwrap();
    h.frame(clock(P, P, P)).unwrap();
    let a = h.drawable.unwrap();
    h.post(2 * P, "set 2").unwrap();
    h.frame(clock(2 * P, 2 * P, P)).unwrap();
    h.replies(&[
        Reply {
            generation: a.generation,
            submission: SubmissionId(0),
            body: ReplyBody::DeviceLost {
                generation: a.generation,
            },
        },
        reply(a, Presentation::Presented { at: 12 }),
    ]);
    assert_eq!(h.measurements, [(HostTime(P), HostTime(12))]);
    h.frame(clock(3 * P, 3 * P, P)).unwrap();
    h.presented(h.drawable.unwrap(), HostTime(42));
    assert_eq!(
        h.measurements,
        [(HostTime(P), HostTime(12)), (HostTime(2 * P), HostTime(42))]
    );
    assert_eq!(h.mount.counts().skipped, 0);
}

#[test]
fn rest_preserves_a_time_revealed_by_later_presents() {
    let mut h = Host::new();
    h.trace.borrow_mut().poll_ns = Some(2_000_000_000);
    h.frame(clock(0, 0, P)).unwrap();
    h.post(P, "set 0").unwrap();
    let (answer, _) = h.frame(clock(P, P, P)).unwrap();
    assert_eq!(answer.inputs.admitted, 1);
    assert_eq!(answer.next, Next::Rest);
    let a = h.drawable.unwrap();
    for i in 2..6 {
        h.post(i * P, "set 1").unwrap();
        h.frame(clock(i * P, i * P, P)).unwrap();
    }
    h.presented(a, HostTime(123));
    assert_eq!(h.measurements, [(HostTime(P), HostTime(123))]);
    assert_eq!(h.mount.counts().not_reported, 0);
}

#[test]
fn a_late_skip_after_a_shown_successor_leaves_the_world_resting() {
    let mut h = Host::mount(r#"{"start":0}"#, None, Format::Rgba8Unorm).unwrap();
    h.frame(clock(0, 0, P)).unwrap();
    let a = h.drawable.unwrap();
    h.handle.size(WindowId(1), facts()).unwrap();
    h.frame(clock(P, P, P)).unwrap();
    h.presented(h.drawable.unwrap(), HostTime(P + 2));
    h.replies(&[reply(a, Presentation::PresentSkipped)]);
    h.trace.borrow_mut().update = Some(clock(2 * P, 2 * P, P));
    assert!(matches!(
        h.mount.turn(BOUND).unwrap(),
        Turn::Wait(Next::Rest)
    ));
}

#[cfg(debug_assertions)]
#[test]
fn invalid_admitted_count_is_refused_before_submit() {
    let mut h = Host::new();
    h.trace.borrow_mut().invent_admission = true;
    assert!(h.frame(clock(0, 0, P)).is_err());
    assert!(h.trace.borrow().frames.is_empty());
}

#[test]
fn loss_of_focus_saves_once_between_frames() {
    let mut h = Host::new();
    h.handle.focus(HostTime(1), WallTime(19), false).unwrap();
    h.handle.focus(HostTime(2), WallTime(20), false).unwrap();
    h.frame(clock(0, 0, P)).unwrap();
    assert_eq!(h.trace.borrow().saves, [WallTime(19)]);
}

#[test]
fn stops_remain_in_order_with_an_open_absence() {
    let mut h = Host::new();
    for i in [10, 30] {
        h.handle.stop(WallTime(i)).unwrap();
        h.handle.start(WallTime(i + 10)).unwrap();
    }
    h.handle.stop(WallTime(50)).unwrap();
    assert!(matches!(
        h.mount.turn(BOUND).unwrap(),
        Turn::Wait(Next::Rest)
    ));
    assert_eq!(
        h.trace.borrow().saves,
        [WallTime(10), WallTime(30), WallTime(50)]
    );
    assert_eq!(
        h.trace.borrow().states,
        [
            (Event::Interrupt, WallTime(10)),
            (Event::Restore, WallTime(20)),
            (Event::Interrupt, WallTime(30)),
            (Event::Restore, WallTime(40)),
            (Event::Interrupt, WallTime(50))
        ]
    );
}

#[test]
fn ledger_pressure_preserves_the_next_key_release() {
    let mut h = Host::new();
    h.frame(clock(0, 0, P)).unwrap();
    for i in 1..=11 {
        for _ in 0..MAX_INPUTS {
            h.post(i, "set 1").unwrap();
        }
        h.frame(clock(i * P, i * P, P)).unwrap();
        h.replies(&[reply(h.drawable.unwrap(), Presentation::PresentSkipped)]);
    }
    h.admit(Input::Device {
        at: HostTime(12 * P),
        event: E::Key {
            code: 32,
            down: false,
        },
    })
    .unwrap();
    h.trace.borrow_mut().commands_only = false;
    h.frame(clock(12 * P, 12 * P, P)).unwrap();
    h.presented(h.drawable.unwrap(), HostTime(13 * P));
    assert_eq!(h.mount.counts().unmeasured, 1);
    assert_eq!(h.measurements.len(), MAX_STAMPS);
    assert_eq!(
        h.measurements
            .iter()
            .filter(|(s, _)| *s == HostTime(1))
            .count(),
        MAX_INPUTS - 1
    );
    assert_eq!(
        h.measurements.last(),
        Some(&(HostTime(12 * P), HostTime(13 * P)))
    );
}

#[test]
fn a_window_ended_before_take_never_attaches() {
    let mut h = Host::new();
    h.handle
        .end_window(WindowId(1), WallTime(4))
        .unwrap()
        .wait(Duration::ZERO);
    h.handle
        .window(WindowId(2), script::Window::default(), facts(), WallTime(5))
        .unwrap();
    h.handle
        .end_window(WindowId(2), WallTime(6))
        .unwrap()
        .wait(Duration::ZERO);
    assert!(matches!(
        h.mount.turn(BOUND).unwrap(),
        Turn::Wait(Next::Rest)
    ));
    assert_eq!(h.trace.borrow().sizes.len(), 1);
}

#[test]
fn dropping_the_mount_completes_a_pending_end() {
    for terminal in [false, true] {
        let (mut mount, mut handle, trace) = script::open("{}", None, Format::Rgba8Unorm).unwrap();
        let wait = handle.end_window(WindowId(1), WallTime(1)).unwrap();
        let before_drop = handle.end_window(WindowId(1), WallTime(1)).unwrap();
        trace.borrow_mut().on_world_drop = Some(Box::new(move || {
            assert_eq!(before_drop.wait(Duration::ZERO), WindowEnd::Completed)
        }));
        if terminal {
            handle.unmount(WallTime(2), true).unwrap();
            assert!(matches!(mount.turn(BOUND).unwrap(), Turn::Ended));
        }
        drop(mount);
        assert_eq!(wait.wait(Duration::ZERO), WindowEnd::Completed);
    }
}

#[test]
fn generation_one_is_replaced_at_two_and_a_wrong_answer_is_reported_once() {
    for wrong in [false, true] {
        let (mount, handle, t) = script::open_at_generation(1).unwrap();
        let mut h = Host::from_parts(mount, handle, t.clone());
        h.frame(clock(0, 0, P)).unwrap();
        let dead = h.drawable.unwrap();
        h.replies(&[Reply {
            submission: SubmissionId(0),
            generation: 1,
            body: ReplyBody::DeviceLost { generation: 1 },
        }]);
        assert_eq!(t.borrow().events, [Event::Lose]);
        h.handle
            .end_window(WindowId(1), WallTime(1))
            .unwrap()
            .wait(Duration::ZERO);
        h.mount.turn(BOUND).unwrap();
        t.borrow_mut().wrong_generation = wrong;
        h.handle
            .window(WindowId(2), script::Window::default(), facts(), WallTime(2))
            .unwrap();
        if wrong {
            assert!(h
                .mount
                .turn(BOUND)
                .unwrap_err()
                .why
                .0
                .contains("requested generation"));
            assert_eq!(
                t.borrow()
                    .errors
                    .iter()
                    .filter(|e| e.0.contains("requested generation"))
                    .count(),
                1
            );
        } else {
            h.frame(clock(P, P, P)).unwrap();
            assert_eq!(t.borrow().registers, [1, 2]);
            assert_eq!(h.drawable.unwrap().generation, 2);
            let live = h.drawable.unwrap();
            assert!(t.borrow().delivered.iter().any(|r| r.generation == 2
                && r.submission == live.submission
                && r.body == ReplyBody::Committed));
            assert!(t.borrow().errors.is_empty());
            h.presented(dead, HostTime(55));
            h.presented(
                Drawable {
                    submission: live.submission,
                    generation: dead.generation,
                },
                HostTime(55),
            );
            assert_eq!(h.mount.counts().presented, 0);
            h.presented(live, HostTime(56));
            assert_eq!(h.mount.counts().presented, 1);
        }
    }
}

#[test]
fn an_upload_at_rest_releases_its_update_binding() {
    let mut h = Host::mount(r#"{"start":0}"#, None, Format::Rgba8Unorm).unwrap();
    h.trace.borrow_mut().commands_only = true;
    assert_eq!(h.frame(clock(0, 0, P)).unwrap().0.next, Next::Rest);
    assert_eq!(h.trace.borrow().bindings_released, 1);
    assert!(h.trace.borrow().frames[0].2.picture().is_none());
}

#[test]
fn a_late_end_and_size_cannot_touch_the_attached_window() {
    let mut h = Host::new();
    let a = h.handle.end_window(WindowId(1), WallTime(1)).unwrap();
    h.handle
        .window(WindowId(2), script::Window::default(), facts(), WallTime(2))
        .unwrap();
    h.frame(clock(0, 0, P)).unwrap();
    let n = h.trace.borrow().sizes.len();
    h.handle.size(WindowId(1), facts()).unwrap();
    let late = h.handle.end_window(WindowId(1), WallTime(3)).unwrap();
    assert_eq!(a.id, late.id);
    assert_eq!(late.wait(Duration::ZERO), WindowEnd::Completed);
    h.frame(clock(P, P, P)).unwrap();
    assert_eq!(h.trace.borrow().sizes.len(), n);
    assert_eq!(h.trace.borrow().events, [Event::Hide, Event::Show]);
}

#[test]
fn a_reserved_focus_loss_follows_full_input_and_precedes_the_next_key() {
    let (mount, handle, t) = script::open_fixture("{}", None, Format::Rgba8Unorm, true).unwrap();
    let mut h = Host::from_parts(mount, handle, t.clone());
    h.frame(clock(0, 0, P)).unwrap();
    for _ in 0..MAX_INPUTS {
        h.post(P, "set 1").unwrap();
    }
    while h.handle.pressure(Level::Nominal, Level::Nominal).is_ok() {}
    h.handle.focus(HostTime(P), WallTime(19), false).unwrap();
    h.frame(clock(P, P, P)).unwrap();
    h.handle.focus(HostTime(P + 1), WallTime(20), true).unwrap();
    h.admit(Input::Device {
        at: HostTime(P + 2),
        event: E::Key {
            code: 32,
            down: true,
        },
    })
    .unwrap();
    h.frame(clock(2 * P, 2 * P, P)).unwrap();
    assert_eq!(t.borrow().saves, [WallTime(19)]);
    let t = t.borrow();
    assert_eq!(t.tape[0].inputs.len(), MAX_INPUTS + 1);
    assert_eq!(t.tape[0].inputs.last(), Some(&Message::Focus(false)));
    assert!(matches!(
        t.tape.last().unwrap().inputs.as_slice(),
        [
            Message::Focus(true),
            Message::Device {
                event: E::Key { down: true, .. },
                ..
            }
        ]
    ));
}

#[test]
fn a_poll_only_executor_keeps_one_deadline_through_every_idle_state() {
    for state in ["rest", "sleep", "hidden", "interrupted"] {
        for answers in [false, true] {
            let mut h = Host::mount(
                if state == "sleep" {
                    "{}"
                } else {
                    r#"{"start":0}"#
                },
                None,
                Format::Rgba8Unorm,
            )
            .unwrap();
            h.trace.borrow_mut().poll_ns = Some(5);
            h.frame(clock(0, 0, P / 4)).unwrap();
            let d = h.drawable.unwrap();
            if state == "hidden" {
                h.handle.visible(false, WallTime(4)).unwrap();
            }
            if state == "interrupted" {
                h.handle.stop(WallTime(4)).unwrap();
            }
            assert!(
                matches!(
                    h.mount.turn(BOUND).unwrap(),
                    Turn::Wait(Next::Sleep(HostTime(5)))
                ),
                "{state}"
            );
            let trace = h.trace.clone();
            let mut handle = h.handle;
            h.trace.borrow_mut().on_update = Some(Box::new(move |_| {
                let mut t = trace.borrow_mut();
                assert_eq!(t.deadlines.last(), Some(&Some(5)));
                t.now = 2_000_000_000;
                if answers {
                    t.replies.push(reply(d, Presentation::NotReported));
                }
                t.on_update = Some(Box::new(move |_| {
                    handle.unmount(WallTime(6), false).unwrap()
                }));
            }));
            let result = h.mount.run(BOUND);
            if answers {
                result.unwrap();
                assert_eq!(h.mount.counts().not_reported, 1);
                assert!(h
                    .trace
                    .borrow()
                    .delivered
                    .contains(&reply(d, Presentation::NotReported)));
            } else {
                assert!(result.unwrap_err().why.0.contains("presentation expiry"));
                assert_eq!(h.mount.counts().not_reported, 0);
            }
        }
    }
}

#[test]
fn refused_and_faulted_submissions_have_no_picture_outcome() {
    for fault in [false, true] {
        let mut h = Host::new();
        h.trace.borrow_mut().mismatch = true;
        let id = SubmissionId(1);
        let body = if fault {
            ReplyBody::Fault {
                command_index: None,
                reason: "backend fault".into(),
            }
        } else {
            ReplyBody::Refused(exact_gpu_device::Refusal {
                command_index: 0,
                reason: "commands refused".into(),
            })
        };
        let r = Reply {
            submission: id,
            generation: 7,
            body,
        };
        h.trace.borrow_mut().replies.push(r.clone());
        h.frame(clock(0, 0, P)).unwrap();
        assert!(h.trace.borrow().delivered.contains(&r));
        assert_eq!(h.trace.borrow().events.contains(&Event::Lose), !fault);
        assert_eq!(h.mount.counts(), Outcomes::default());
        h.trace.borrow_mut().now = 3_000_000_000;
        h.mount.turn(BOUND).unwrap();
        assert_eq!(h.mount.counts(), Outcomes::default());
    }
}

#[test]
fn sticky_end_precedes_a_full_backlog_and_reports_one_missed_bound() {
    let mut h = Host::new();
    while h.handle.pressure(Level::Nominal, Level::Fair).is_ok() {}
    let a = h.handle.end_window(WindowId(1), WallTime(3)).unwrap();
    assert_eq!(a.wait(Duration::ZERO), WindowEnd::TimedOut { first: true });
    assert_eq!(a.wait(Duration::ZERO), WindowEnd::TimedOut { first: false });
    h.handle
        .window(WindowId(2), script::Window::default(), facts(), WallTime(4))
        .unwrap();
    let trace = h.trace.clone();
    h.trace.borrow_mut().on_frame = Some(Box::new(move || {
        assert_eq!(trace.borrow().events, [Event::Hide, Event::Show]);
        assert_eq!(a.wait(Duration::ZERO), WindowEnd::Completed);
    }));
    h.frame(clock(0, 0, P)).unwrap();
    let t = h.trace.borrow();
    assert_eq!(t.timeouts, [WindowId(1)]);
    assert!(
        t.log.iter().position(|s| *s == "detach").unwrap()
            < t.log.iter().position(|s| *s == "pressure").unwrap()
    );
}

#[test]
fn cancelled_launch_answers_its_holder() {
    let (mut handle, notices) = channel::<E, ()>();
    let end = handle.end_window(WindowId(1), WallTime(1)).unwrap();
    handle.unmount(WallTime(2), false).unwrap();
    let mount = Mount::open(
        Forecast::new(1.try_into().unwrap()).unwrap(),
        Recorder::new(1, Capabilities(0)),
        notices,
        Launch {
            at: WallTime(0),
            make: interim::ROW.make,
            args: "{}",
            kept: None,
            window: (),
            facts: facts(),
        },
    )
    .unwrap();
    assert!(mount.is_none());
    assert_eq!(end.wait(Duration::ZERO), WindowEnd::Completed);
}

#[test]
fn terminal_release_answers_the_holder_before_dropping_its_window() {
    use std::sync::{Arc, Mutex};
    for unmount in [false, true] {
        let mut h = Host::new();
        let slot = Arc::new(Mutex::new(None::<WindowWait>));
        let observed = Arc::new(Mutex::new(None));
        let owner = slot.clone();
        let result = observed.clone();
        let window = script::Window(Some(Box::new(move || {
            *result.lock().unwrap() =
                Some(owner.lock().unwrap().as_ref().unwrap().wait(Duration::ZERO));
        })));
        h.handle
            .window(WindowId(2), window, facts(), WallTime(2))
            .unwrap();
        h.frame(clock(0, 0, P)).unwrap();
        *slot.lock().unwrap() = Some(h.handle.end_window(WindowId(2), WallTime(3)).unwrap());
        if unmount {
            h.handle.unmount(WallTime(4), true).unwrap();
            h.mount.turn(BOUND).unwrap();
        }
        drop(h.mount);
        assert_eq!(*observed.lock().unwrap(), Some(WindowEnd::Completed));
    }
}

#[test]
fn a_resting_upload_polls_a_late_backend_fault_without_a_picture() {
    let mut h = Host::mount(r#"{"start":0}"#, None, Format::Rgba8Unorm).unwrap();
    h.trace.borrow_mut().commands_only = true;
    h.trace.borrow_mut().poll_ns = Some(9);
    h.frame(clock(0, 0, P)).unwrap();
    assert!(matches!(
        h.mount.turn(BOUND).unwrap(),
        Turn::Wait(Next::Sleep(HostTime(9)))
    ));
    let r = Reply {
        submission: SubmissionId(1),
        generation: 7,
        body: ReplyBody::Fault {
            command_index: None,
            reason: "upload fault".into(),
        },
    };
    h.trace.borrow_mut().replies.push(r.clone());
    h.trace.borrow_mut().now = 9;
    assert!(matches!(
        h.mount.turn(BOUND).unwrap(),
        Turn::Wait(Next::Rest)
    ));
    assert!(h.trace.borrow().delivered.contains(&r));
    assert_eq!(h.mount.counts(), Outcomes::default());
}

#[test]
fn the_first_expiry_can_belong_to_a_later_submission() {
    let mut h = Host::new();
    h.trace.borrow_mut().earlier_expiry = Some((SubmissionId(2), P + 2));
    h.frame(clock(0, 0, P)).unwrap();
    h.frame(clock(P, P, P)).unwrap();
    h.trace.borrow_mut().now = P + 2;
    assert!(h
        .mount
        .turn(BOUND)
        .unwrap_err()
        .why
        .0
        .contains("presentation expiry"));
    assert_eq!(h.mount.counts().not_reported, 0);
}

#[cfg(exact_game_two_contacts)]
#[test]
fn each_accepted_down_can_end_when_inputs_and_notices_are_full() {
    use exact_game_mount::{ContactEdge, UnsentKind};
    let (mount, handle, t) = script::open_fixture("{}", None, Format::Rgba8Unorm, true).unwrap();
    let mut h = Host::from_parts(mount, handle, t.clone());
    h.frame(clock(0, 0, P)).unwrap();
    let key = |slot: u16, down| E::Key {
        code: 32 + slot,
        down,
    };
    for slot in [0, 1] {
        h.handle
            .contact_input(HostTime(P), key(slot, true), slot as u8, ContactEdge::Begin)
            .unwrap();
    }
    for _ in 0..MAX_INPUTS - 4 {
        h.post(P, "set 1").unwrap();
    }
    assert!(h.post(P, "set 1").is_err());
    while h.handle.pressure(Level::Nominal, Level::Nominal).is_ok() {}
    for slot in [1, 0] {
        assert_eq!(
            h.handle
                .contact_input(
                    HostTime(P),
                    key(slot, true),
                    slot as u8,
                    ContactEdge::Sample
                )
                .unwrap_err()
                .kind,
            UnsentKind::Capacity
        );
        h.handle
            .contact_input(HostTime(P), key(slot, false), slot as u8, ContactEdge::End)
            .unwrap();
    }
    assert_eq!(
        h.handle
            .contact_input(HostTime(P), key(0, false), 0, ContactEdge::End)
            .unwrap_err()
            .kind,
        UnsentKind::Invalid
    );
    h.handle.focus(HostTime(P), WallTime(19), false).unwrap();
    h.frame(clock(P, P, P)).unwrap();
    let t = t.borrow();
    let inputs = &t.tape[0].inputs;
    assert_eq!(inputs.len(), MAX_INPUTS + 1);
    assert!(matches!(
        &inputs[MAX_INPUTS - 2..],
        [
            Message::Device {
                event: E::Key {
                    code: 33,
                    down: false
                },
                ..
            },
            Message::Device {
                event: E::Key {
                    code: 32,
                    down: false
                },
                ..
            },
            Message::Focus(false)
        ]
    ));
}
