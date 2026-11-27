//! Returned faults at the document and publication boundaries.
#[path = "support/interim_plan.rs"]
mod interim_plan;
use interim_plan::INTERIM_TEXT_PLAN;
extern crate alloc;
use exact_core as engine;
#[path = "txn_refusal/support.rs"]
mod support;
use exact_core::demand::{DemandValue::Int, RootKind};
use exact_core::window::WindowRequest::Seek;
use exact_core::{CoreFault, CoreSession, CoreVerdict, RefusalCause};
use std::collections::BTreeSet;
use support::{container, refused, Fixture, Site};

#[test]
fn query_error_ends_the_scoped_read_before_returning() {
    let mut s = CoreSession::new(1);
    let x = s.source(Int(1)).unwrap();
    assert_eq!(
        s.turn(|t| {
            let result = t.into_view(|q| {
                q.read_cell(x)?;
                Err::<(), _>(CoreFault::DivByZero)
            });
            assert_eq!(t.root_count(x, RootKind::IntoView), 0);
            result
        }),
        Err(CoreVerdict::Refused(RefusalCause::Fault(
            CoreFault::DivByZero
        )))
    );
}

const CASES: &[(&str, &[&str], Site)] = &[
    (
        "window/apply",
        &["live_times", "side_channels"],
        Site::BeforeSwap,
    ),
    (
        "fault/into_view",
        &[
            "following_read",
            "protocol_and_receipts",
            "retained_tree",
            "side_channels",
        ],
        Site::IntoView,
    ),
    (
        "phase/outer",
        &["following_read", "kernel_bytes", "side_channels"],
        Site::IntoView,
    ),
    (
        "phase/nested",
        &[
            "following_read",
            "kernel_bytes",
            "live_membership",
            "side_channels",
        ],
        Site::LayoutReceipt,
    ),
    (
        "window/into_view",
        &[
            "next_ordinary_apply",
            "protocol_and_receipts",
            "retained_tree",
            "side_channels",
        ],
        Site::IntoView,
    ),
    (
        "window/held_edge",
        &[
            "kernel_bytes",
            "live_membership",
            "live_times",
            "protocol_and_receipts",
            "side_channels",
        ],
        Site::BeforeSwap,
    ),
    (
        "window/deferred_edge",
        &["side_channels"],
        Site::LayoutReceipt,
    ),
    (
        "absorbed/false",
        &["absorbed_retry", "queued_request_retained", "side_channels"],
        Site::LayoutReceipt,
    ),
    (
        "absorbed/true",
        &["absorbed_retry", "queued_request_retained", "side_channels"],
        Site::LayoutReceipt,
    ),
];

fn cause(site: Site) -> CoreFault {
    if site == Site::BeforeSwap {
        CoreFault::AllocationRefused
    } else {
        CoreFault::DivByZero
    }
}
fn observer(case: &str, name: &str, actual: &mut Fixture, control: &mut Fixture) -> bool {
    match name {
        "following_read" | "next_ordinary_apply" => {
            let next = control.follow().unwrap();
            actual.follow() == Ok(next)
                && actual.scene() == control.scene()
                && actual.publication() == control.publication()
        }
        "kernel_bytes" => {
            actual.scene() == control.scene() && actual.publication() == control.publication()
        }
        "retained_tree" => {
            actual.scene() == control.scene() && actual.members() == control.members()
        }
        "live_membership" => {
            let a = actual.s.reader().child_order(actual.root);
            let b = control.s.reader().child_order(control.root);
            a.len() == b.len()
                && (0..a.len()).all(|i| a.get(i) == b.get(i))
                && actual.members() == control.members()
        }
        "protocol_and_receipts" => {
            let w = actual.s.window(actual.root).unwrap();
            w.version() == control.s.window(control.root).unwrap().version()
                && actual.queues() == control.queues()
                && actual.s.status().unwrap().refusal
                    == Some(RefusalCause::Fault(cause(
                        CASES.iter().find(|row| row.0 == case).unwrap().2,
                    )))
                && actual.s.pending_status_marker()
        }
        "live_times" => {
            actual.s.door().live_timers() == control.s.door().live_timers()
                && actual.s.take_scheduled_timers() == control.s.take_scheduled_timers()
        }
        "side_channels" => {
            actual.queues() == control.queues()
                && actual.s.effects() == control.s.effects()
                && actual.publication() == control.publication()
        }
        "queued_request_retained" => {
            actual.queues() == control.queues()
                && actual.s.window(actual.root).unwrap().queued(Seek, 1) == Some(2..4)
        }
        "absorbed_retry" => {
            let property = case == "absorbed/true";
            for repair in [false, true] {
                assert_eq!(control.retry_binding(property, repair), repair);
                if actual.retry_binding(property, repair) != repair
                    || actual.scene() != control.scene()
                    || actual.queues() != control.queues()
                {
                    return false;
                }
            }
            true
        }
        _ => panic!("unknown observer {name}"),
    }
}

#[test]
fn strict_refusal_inventory() {
    let mut executed_observers = BTreeSet::new();
    let mut failures = Vec::new();
    for &(case, names, site) in CASES {
        let mut passing = Fixture::new(10);
        passing.attempt(case, Site::Commit).unwrap();
        assert_eq!(passing.s.door().live_timers(), 2);
        assert_eq!(passing.s.effects(), &[17, 29]);
        assert_eq!(passing.s.window(passing.root).unwrap().visible(), 1..3);
        for &name in names {
            let mut subject = Fixture::new(10);
            let mut control = Fixture::new(10);
            if case.starts_with("absorbed/") {
                for f in [&mut subject, &mut control] {
                    // Observe the unset binding before the structural refusal, keeping the seek prefix.
                    let property = case == "absorbed/true";
                    assert!(!f.observe_binding(property));
                }
            }
            assert_eq!(subject.attempt(case, site), Err(refused(cause(site))));
            if !observer(case, name, &mut subject, &mut control) {
                failures.push((case, name));
            }
            assert!(executed_observers.insert((case, name)));
        }
    }
    if std::env::var("EXACT_TXN_STRICT").as_deref() == Ok("1") {
        eprintln!(
            "executed_observers={} awaited_failures={}",
            executed_observers.len(),
            failures.len()
        );
    }
    assert_eq!(executed_observers.len(), 29);
    assert!(failures.is_empty(), "unrestored observations {failures:?}");
}

#[test]
fn independent_fault_sites_restore_solver_allocator_output_and_following_turn() {
    for site in [
        Site::FirstWrite,
        Site::IntoView,
        Site::LayoutReceipt,
        Site::BeforeSwap,
    ] {
        let mut subject = Fixture::new(10);
        let mut control = Fixture::new(10);
        let epoch = subject.s.reader().epoch();
        #[cfg(debug_assertions)]
        let before = subject.s.counters();
        let outcome_count = subject.s.outcomes().len();
        assert_eq!(
            subject.attempt("window/into_view", site),
            Err(refused(cause(site)))
        );
        #[cfg(debug_assertions)]
        if site == Site::BeforeSwap {
            assert!(subject.s.counters().pages_prepared > before.pages_prepared);
        }
        assert_eq!(subject.s.outcomes().len(), outcome_count + 1);
        assert_eq!(
            subject.s.status().unwrap().refusal,
            Some(RefusalCause::Fault(cause(site)))
        );
        assert_eq!(subject.s.reader().epoch(), epoch);
        assert_eq!(
            subject.s.committed(subject.source),
            control.s.committed(control.source)
        );
        assert_eq!(subject.scene(), control.scene());
        assert_eq!(subject.members(), control.members());
        assert_eq!(subject.queues(), control.queues());
        assert_eq!(subject.s.effects(), control.s.effects());
        assert_eq!(subject.publication(), control.publication());
        assert_eq!(subject.follow().unwrap(), control.follow().unwrap());
        assert_eq!(subject.publication(), control.publication());
    }
}

#[test]
fn constant_window_edits_and_refusals_visit_only_departures_and_arrivals() {
    #[cfg(debug_assertions)]
    let mut baseline = None;
    for n in [10, 100, 1000, 10000] {
        let mut f = Fixture::new(n);
        #[cfg(debug_assertions)]
        let mut work = Vec::new();
        for site in [Site::BeforeSwap, Site::Commit] {
            #[cfg(debug_assertions)]
            let old = f.s.counters();
            let result = f.attempt("window/held_edge", site);
            assert_eq!(
                result,
                if site == Site::Commit {
                    Ok(())
                } else {
                    Err(refused(cause(site)))
                }
            );
            #[cfg(debug_assertions)]
            {
                let now = f.s.counters();
                assert_eq!(now.window_row_visits - old.window_row_visits, 2);
                work.push((
                    now.arena_row_visits - old.arena_row_visits,
                    now.settlement_row_visits - old.settlement_row_visits,
                    now.journal_replays - old.journal_replays,
                    now.pages_prepared - old.pages_prepared,
                    f.s.layout_counters(),
                ));
            }
        }
        #[cfg(debug_assertions)]
        assert_eq!(baseline.get_or_insert_with(|| work.clone()), &work);
        let inner = f.inner;
        let root = f.root;
        f.s.turn(|t| {
            t.into_view(|q| {
                q.document(root, |d| {
                    d.queue_window(exact_core::window::WindowRequest::HeldEdge, n - 2..n)?;
                    let mut calls = Vec::new();
                    d.apply_window(exact_core::window::WindowRequest::HeldEdge, |i| {
                        calls.push(i);
                        container(i)
                    })?;
                    assert_eq!(calls, [n - 2, n - 1]);
                    Ok(())
                })
            })
        })
        .unwrap();
        assert!(f.s.reader().get(inner).is_none());
        assert!(f.s.window(inner).is_none());
    }
}

#[test]
fn backward_and_disjoint_seeks_keep_the_window_between_its_siblings() {
    use exact_core::layout_seam::{Constraints, LayoutKind};
    let mut s = CoreSession::new(1);
    let (parent, prefix, suffix) = s
        .turn(|t| {
            let p = t.layout_node(
                "",
                None,
                LayoutKind::Container,
                Constraints::new(6400, 6400),
                Default::default(),
            )?;
            let prefix = t.layout_node(
                "first",
                Some(p),
                LayoutKind::Text,
                Constraints::default(),
                Default::default(),
            )?;
            t.mount_window(p, 10)?;
            let suffix = t.layout_node(
                "last",
                Some(p),
                LayoutKind::Text,
                Constraints::default(),
                Default::default(),
            )?;
            Ok((p, prefix, suffix))
        })
        .unwrap();
    for desired in [4..7, 3..6, 0..2, 8..8, 8..10] {
        s.turn(|t| {
            t.queue_window(parent, Seek, desired.clone())?;
            t.into_view(|q| q.document(parent, |d| d.apply_window(Seek, support::leaf)))
        })
        .unwrap();
        let w = s.window(parent).unwrap();
        let expected: Vec<_> = core::iter::once(prefix)
            .chain(desired.map(|i| w.member(i).unwrap()))
            .chain([suffix])
            .collect();
        let order = s.reader().child_order(parent);
        let actual: Vec<_> = (0..order.len()).map(|i| order.get(i).unwrap()).collect();
        assert_eq!(actual, expected);
        let rev = s.take_revision().unwrap();
        s.acknowledge(rev.epoch).unwrap();
    }
    s.reload_plan(INTERIM_TEXT_PLAN).unwrap();
    assert!(s.window(parent).is_none());
    assert_eq!(s.reader().len(), 1);
}

#[test]
fn restoration_observers_detect_session_changes() {
    use exact_core::style_ir::StylePropId;
    for seed in [
        "scene",
        "allocator",
        "root_slots",
        "node",
        "released_effect",
    ] {
        for inject in [false, true] {
            let mut subject = Fixture::new(10);
            let mut control = Fixture::new(10);
            subject
                .attempt("phase/nested", Site::LayoutReceipt)
                .unwrap_err();
            let (root, source) = (subject.root, subject.source);
            let correct = match seed {
                "scene" => {
                    if inject {
                        subject
                            .s
                            .turn(|t| {
                                t.set_style_value(root, StylePropId::HEIGHT, support::length(4096))
                            })
                            .unwrap();
                    }
                    observer("phase/nested", "kernel_bytes", &mut subject, &mut control)
                }
                "allocator" => {
                    if inject {
                        subject
                            .s
                            .turn(|t| {
                                let leaked = t.create_text("temporary")?;
                                t.remove(leaked)
                            })
                            .unwrap();
                    }
                    subject.follow().unwrap().0 == control.follow().unwrap().0
                }
                "root_slots" => {
                    if inject {
                        subject.s.turn(|t| t.write_cell(source, Int(91))).unwrap();
                    }
                    subject.s.committed(source) == control.s.committed(control.source)
                }
                "node" => {
                    if inject {
                        subject
                            .s
                            .turn(|t| t.set_text(subject.inner, "unrestored"))
                            .unwrap();
                    }
                    observer(
                        "fault/into_view",
                        "retained_tree",
                        &mut subject,
                        &mut control,
                    )
                }
                "released_effect" => {
                    if inject {
                        subject.s.turn(|t| t.propose_effect(29)).unwrap();
                    }
                    subject.s.effects() == control.s.effects()
                }
                _ => unreachable!(),
            };
            assert_eq!(correct, !inject, "{seed}");
        }
    }
}
