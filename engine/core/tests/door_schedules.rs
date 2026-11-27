#![forbid(unsafe_code)]
#[path = "door_schedules/subject.rs"]
mod subject;
use exact_core::{
    demand::{DemandValue::Int, Expr},
    door::{CapabilityClass::*, DoorVerdict},
    layout_seam::{Constraints, LayoutKind},
    style_ir::{StyleOperand, StylePropId, StyleValue},
    CoreFault, CoreVerdict, RefusalCause,
};
use exact_model::{
    fixtures::Fixture, Answer, Call, Command, Completion, DoorSubject, Ticket, Verdict,
};
use subject::{reply, Host, Subject, HOSTS};

fn deliver(ticket: Ticket, sequence: u64) -> Command {
    Command::Deliver {
        ticket,
        completion: Completion {
            sequence,
            answer: Answer::Value(7),
        },
    }
}
fn refused(f: CoreFault) -> CoreVerdict {
    CoreVerdict::Refused(RefusalCause::Fault(f))
}

#[test]
fn durable_across_reload_retires_ui_and_admits_operation_once() {
    for host in HOSTS {
        let mut s = Subject::new(Fixture::Durable, host);
        let durable = s.setup();
        s.step(Command::Call {
            owner: 3,
            call: Call::Posted,
            action: 1,
        });
        let ui = s.step(Command::Drain).records[0].released[0];
        let old_ui = s.core.door().ui_scope();
        s.core.door().retire_scope(old_ui).unwrap();
        s.step(Command::Reload);
        assert_eq!(s.retained(ui), host == Host::Keep);
        assert!(s.retained(durable));
        assert_eq!(s.step(deliver(ui, 0)).verdict, Verdict::StaleGeneration);
        assert_eq!(s.step(deliver(durable, 0)).verdict, Verdict::Accepted);
        let epoch = s.core.reader().epoch();
        assert_eq!(s.step(deliver(durable, 0)).verdict, Verdict::Consumed);
        assert_eq!(s.core.reader().epoch(), epoch);
        assert_eq!(s.core.reader().node_at(0).unwrap().text, "7");
    }
}

#[test]
fn refused_completion_duplicate_and_trapping_status_observer() {
    for host in HOSTS {
        for fixture in [Fixture::Timer, Fixture::Subscription, Fixture::Durable] {
            let mut s = Subject::new(fixture, host);
            let ticket = s.setup();
            let cap = s.packet(ticket);
            let cell = s.core.door().status_cell(cap).unwrap();
            let epoch = s.core.reader().epoch();
            assert_eq!(
                s.core.door().live_timers(),
                u32::from(fixture == Fixture::Timer)
            );
            s.step(Command::RefuseNext);
            assert_eq!(s.step(deliver(ticket, 0)).verdict, Verdict::CommitRefused);
            let terminal = s.core.status().unwrap();
            assert_eq!(terminal.completion, Some(cap));
            assert_eq!(
                terminal.refusal,
                Some(RefusalCause::Fault(CoreFault::DivByZero))
            );
            assert_eq!(cell.refusal(), terminal.refusal);
            let outcomes = s.core.outcomes().len();
            let clocks = s.core.clocks();
            assert_eq!(s.step(deliver(ticket, 0)).verdict, Verdict::Consumed);
            assert_eq!(s.core.outcomes().len(), outcomes);
            assert_eq!(s.core.clocks(), clocks);
            assert_eq!(s.core.status(), Some(terminal));
            assert_eq!(s.core.reader().epoch(), epoch);
            assert_eq!(s.core.reader().node_at(0).unwrap().text, "Hello world");

            let zero = s.core.source(Int(0)).unwrap();
            let trap = s.core.derive(Expr::Divide(zero, zero)).unwrap();
            assert_eq!(
                s.core.turn(|t| {
                    assert_eq!(t.pending_status(), Some(terminal));
                    t.propose_effect(88)?;
                    t.read_cell(trap)
                }),
                Err(refused(CoreFault::DivByZero))
            );
            assert!(s.core.pending_status_marker());
            assert_eq!(s.core.door().live_timers(), 0);
            assert_eq!(
                s.core
                    .outcomes()
                    .iter()
                    .filter(|r| r.completion == Some(cap))
                    .count(),
                1
            );
            assert_eq!(s.step(deliver(ticket, 1)).verdict, Verdict::Consumed);
            assert_eq!(cell.refusal(), terminal.refusal);
            assert!(s.core.effects().is_empty());
            assert_eq!(s.core.reader().epoch(), epoch);
            s.core
                .turn(|t| {
                    assert_eq!(t.pending_statuses().len(), 2);
                    assert_eq!(t.pending_statuses()[0], terminal);
                    Ok(())
                })
                .unwrap();
            assert!(!s.core.pending_status_marker());
        }
    }
}

#[test]
fn independent_replies_can_reorder_and_cancellation_races_delivery() {
    for host in HOSTS {
        for cancel_first in [false, true] {
            let mut s = Subject::new(Fixture::RetiredReply, host);
            let first = s.setup();
            s.step(Command::Call {
                call: Call::Posted,
                owner: 3,
                action: 0,
            });
            let second = s.step(Command::Drain).records[0].released[0];
            assert_eq!(s.step(deliver(second, 0)).verdict, Verdict::Accepted);
            let epoch = s.core.reader().epoch();
            if cancel_first {
                assert_eq!(s.step(Command::Drop(first)).verdict, Verdict::Dropped);
                assert_eq!(s.step(deliver(first, 0)).verdict, Verdict::Cancelled);
                assert_eq!(s.core.reader().epoch(), epoch);
            } else {
                assert_eq!(s.step(deliver(first, 0)).verdict, Verdict::Accepted);
                assert_eq!(s.step(Command::Drop(first)).verdict, Verdict::Consumed);
                assert_eq!(s.core.reader().node_at(0).unwrap().text, "14");
            }
        }
    }
}

#[test]
fn ordered_gaps_busy_suspension_and_host_authorized_retirement() {
    for host in HOSTS {
        let mut s = Subject::new(Fixture::Subscription, host);
        let ticket = s.setup();
        let cap = s.packet(ticket);
        s.step(Command::Suspend);
        assert_eq!(s.step(deliver(ticket, 0)).verdict, Verdict::Suspended);
        let d = s.core.door();
        let cancelled = d.issue(d.ui_scope(), Timer).unwrap();
        let scope = d.durable_scope(3000);
        let retired = d.issue(scope, Resource).unwrap();
        d.cancel(cancelled).unwrap();
        d.retire_scope(scope).unwrap();
        s.step(Command::Resume);
        for stale in [cancelled, retired] {
            assert_eq!(
                s.core
                    .deliver(stale, reply(stale), |_| panic!("retired continuation")),
                Err::<(), _>(CoreVerdict::Door(DoorVerdict::InvalidIdentity))
            );
        }
        let next = s.core.door().issue(scope, Resource);
        assert_eq!(next, Err(CoreFault::StaleScope));
        let clocks = s.core.clocks();
        assert_eq!(s.step(deliver(ticket, 1)).verdict, Verdict::OutOfOrder);
        assert_eq!(s.core.clocks(), clocks);
        s.core
            .turn(|t| {
                assert_eq!(
                    t.deliver(cap, reply(cap), |_| panic!("nested continuation")),
                    Err::<(), _>(CoreVerdict::Door(DoorVerdict::Busy))
                );
                Ok(())
            })
            .unwrap();
        assert_eq!(s.step(deliver(ticket, 0)).verdict, Verdict::Accepted);
        assert_eq!(s.step(deliver(ticket, 0)).verdict, Verdict::OutOfOrder);
        s.step(Command::RefuseNext);
        assert_eq!(s.step(deliver(ticket, 1)).verdict, Verdict::CommitRefused);
        let d = s.core.door();
        let replacement = d.issue(d.ui_scope(), Subscription).unwrap();
        assert_eq!(replacement.ticket_slot, cap.ticket_slot);
        assert_ne!(replacement.ticket_gen, cap.ticket_gen);
        assert_eq!(s.step(deliver(ticket, 2)).verdict, Verdict::Consumed);
        s.core
            .deliver(replacement, reply(replacement), |_| Ok(()))
            .unwrap();
    }
}

fn unpublished(
    host: Host,
    refuse: Option<bool>,
) -> (u64, u64, Vec<u8>, Vec<exact_core::SlotId>, Vec<u64>) {
    let mut subject = Subject::new(Fixture::Timer, host);
    let ticket = subject.setup();
    let cap = subject.packet(ticket);
    let s = &mut subject.core;
    let root = s
        .turn(|t| {
            t.layout_node(
                "",
                None,
                LayoutKind::Container,
                Constraints::new(6400, 6400),
                Default::default(),
            )
        })
        .unwrap();
    let base = s.take_revision().unwrap();
    s.acknowledge(base.epoch).unwrap();
    let row = s
        .turn(|t| {
            let a = t.layout_node(
                "prior",
                Some(root),
                LayoutKind::Text,
                Constraints::default(),
                Default::default(),
            )?;
            t.layout_node(
                "sibling",
                Some(root),
                LayoutKind::Text,
                Constraints::default(),
                Default::default(),
            )?;
            t.propose_effect(81)?;
            Ok(a)
        })
        .unwrap();
    if let Some(before_swap) = refuse {
        if before_swap {
            s.limits().committed_effects = 1;
        }
        let result = s.deliver(cap, reply(cap), |t| {
            t.set_style_value(
                row,
                StylePropId::HEIGHT,
                Some(StyleOperand::Value(StyleValue::Length(4096))),
            )?;
            t.propose_effect(82)?;
            t.into_view(|q| {
                assert_eq!(q.layout(row)?.rect.height, 4096);
                if before_swap {
                    Ok(())
                } else {
                    Err(CoreFault::DivByZero)
                }
            })
        });
        assert_eq!(
            result,
            Err(refused(if before_swap {
                CoreFault::AllocationRefused
            } else {
                CoreFault::DivByZero
            }))
        );
    }
    let order = s.reader().child_order(root);
    let order = (0..order.len()).map(|i| order.get(i).unwrap()).collect();
    let output = s.take_revision().unwrap();
    let bytes = output.delta.encode().unwrap();
    s.acknowledge(output.epoch).unwrap();
    assert!(s.take_revision().is_none());
    (output.base, output.epoch, bytes, order, s.drain_effects())
}
#[test]
fn prior_unpublished_revision_survives_layout_and_pre_swap_refusal() {
    for host in HOSTS {
        let control = unpublished(host, None);
        for site in [false, true] {
            assert_eq!(unpublished(host, Some(site)), control);
        }
    }
}

#[test]
fn admission_examines_one_issuing_record_across_owner_counts() {
    for host in HOSTS {
        for n in [10, 100, 1000, 10000] {
            let mut s = Subject::new(Fixture::Durable, host);
            let ticket = s.setup();
            let mut extra = Vec::new();
            let d = s.core.door();
            for i in 1..n {
                extra.push(d.issue(d.durable_scope(90_000 + i), Resource).unwrap());
            }
            #[cfg(debug_assertions)]
            let reads = d.admission_record_reads();
            assert_eq!(s.step(deliver(ticket, 0)).verdict, Verdict::Accepted);
            #[cfg(debug_assertions)]
            assert_eq!(s.core.door().admission_record_reads() - reads, 1);
            for i in [0, extra.len() / 2, extra.len() - 1] {
                let cap = extra[i];
                #[cfg(debug_assertions)]
                let reads = s.core.door().admission_record_reads();
                assert_eq!(
                    s.core
                        .deliver(cap, reply(cap), |_| Err::<(), _>(CoreFault::DivByZero)),
                    Err(refused(CoreFault::DivByZero))
                );
                #[cfg(debug_assertions)]
                assert_eq!(s.core.door().admission_record_reads() - reads, 1);
            }
        }
    }
}
