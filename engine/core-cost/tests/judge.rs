//! The judge of the cost laws refuses each seeded reading (LLP 1190 C9): a law broken only
//! at a last target, only at a middle one, only within one bracket, or only in one of a
//! turn's publication attempts, each of which a reading of the first target, of the turn
//! whole or of the attempts added together leaves green. The readings are made here, so
//! the test runs on any host; the command that takes them from the counter is
//! `tests/laws.rs`.
use exact_core_cost::drive::{rows_op_with, Op, Options, APPLICATION, BLOCKED};
use exact_core_cost::judge::*;
use exact_core_cost::{decode, product};

/// A turn as its driver records it, bracket by bracket in the order they ran, with the
/// nodes each publication attempt changes: the seeds alter one bracket of it, before any
/// is added to another.
#[derive(Clone)]
struct Turn {
    phases: Vec<(&'static str, f64)>,
    changes: Vec<usize>,
    bytes: usize,
}
impl Turn {
    /// The bracket `label`'s `nth`, counted from zero.
    fn bracket(&mut self, label: &str, nth: usize) -> &mut f64 {
        let mut at = self.phases.iter_mut().filter(|p| p.0 == label);
        &mut at.nth(nth).expect("a bracket of the turn").1
    }
    fn reading(&self) -> Reading {
        let phases: Vec<(String, u64)> = (self.phases.iter())
            .map(|&(label, cost)| (label.to_string(), cost as u64))
            .collect();
        Reading::of(&phases, &self.changes, self.bytes)
    }
}

/// A turn every law accepts: fixed selective work, a decoder at its allowance, and for a
/// bulk operation work in proportion to the rows; one revision, a take before its
/// acknowledgement and the empty one after.
fn kept(law: Law, allowance: f64, n: usize) -> Turn {
    let bytes = 30 * n;
    let grow = if law == Law::Bulk { n as f64 } else { 1. };
    let decode = if law == Law::Residual {
        allowance * bytes as f64
    } else {
        0.
    };
    Turn {
        phases: vec![
            ("turn", 9_000. * grow + decode),
            ("take", 4_000. * grow),
            (APPLICATION, 700. * grow),
            (BLOCKED, 60.),
            ("acknowledge", 500. * grow),
            ("take", 100.),
        ],
        changes: vec![2, 0, 0],
        bytes,
    }
}
fn rows(subject: Subject, op: Op, n: usize) -> Turn {
    let law = rows_laws(n)
        .into_iter()
        .find(|l| l.0 == subject && l.1.name(n) == op.name(n));
    kept(law.expect("a law of the list").2, DECODE, n)
}
fn notes(turn: usize, n: usize) -> Turn {
    kept(NOTES[turn - 1].2, NOTES_DECODE, n)
}
fn judged_rows(mut read: impl FnMut(Subject, Op, usize) -> Turn) -> Vec<String> {
    judge_rows(|subject, op, n| read(subject, op, n).reading())
}
fn judged_notes(mut read: impl FnMut(usize, usize) -> Turn) -> Vec<String> {
    judge_notes(|turn, n| read(turn, n).reading())
}
/// [`rows`] with the reply into the middle row of `subject` altered by `seed`
/// at each size: a windowed list shows it at the first size alone.
fn reply_middle(
    of: Subject,
    seed: impl Fn(&mut Turn, usize),
) -> impl FnMut(Subject, Op, usize) -> Turn {
    move |subject, op, n| {
        let mut turn = rows(subject, op, n);
        if subject == of && matches!(op, Op::One(i) if i == n / 2) {
            seed(&mut turn, n);
        }
        turn
    }
}
/// The turn publishes nothing.
fn publishes_nothing(turn: &mut Turn, n: usize) {
    if n > SIZES[0] {
        turn.phases = vec![("turn", turn.phases[0].1), ("take", 100.)];
        turn.changes = vec![0];
    }
}
/// [`rows`] with the head press's turn altered by `seed` at each size.
fn press_head(seed: impl Fn(&mut Turn, usize)) -> impl FnMut(Subject, Op, usize) -> Turn {
    move |subject, op, n| {
        let mut turn = rows(subject, op, n);
        if subject == Subject::Rows && matches!(op, Op::Press(0)) {
            seed(&mut turn, n);
        }
        turn
    }
}

/// The reading the row's command took before: the first target of each operation, whole.
fn first_whole(mut read: impl FnMut(Subject, Op, usize) -> Turn) -> Vec<String> {
    let mut failures = vec![];
    for (i, &(subject, op, law)) in rows_laws(SIZES[0]).iter().enumerate() {
        if !op.name(SIZES[0]).ends_with("-head") {
            continue;
        }
        let whole: Vec<f64> = (SIZES.iter())
            .map(|&n| rows_whole(op, &read(subject, rows_laws(n)[i].1, n).reading()))
            .collect();
        failures.extend(judge(&rows_name(subject, op, SIZES[0]), law, &whole));
    }
    failures
}

#[test]
fn the_command_reads_three_targets_of_each_targeted_operation() {
    for n in SIZES {
        let names: Vec<String> = (rows_laws(n).iter())
            .map(|&(subject, op, _)| rows_name(subject, op, n))
            .collect();
        for op in ["press", "reply-one", "insert", "remove"] {
            for at in ["head", "middle", "tail"] {
                assert!(names.contains(&format!("{op}-{at}")), "{op}-{at} at {n}");
            }
        }
        for list in ["list", "window"] {
            for at in ["head", "middle", "tail"] {
                let name = format!("{list}-reply-one-{at}");
                assert!(names.contains(&name), "{name} at {n}");
            }
        }
        for whole in [
            "boot",
            "reply-equal",
            "reply-all",
            "move-head-to-tail",
            "scroll-one-row",
            "parent-property",
        ] {
            assert!(names.iter().any(|name| name == whole), "{whole} at {n}");
        }
        assert_eq!(
            names.len(),
            rows_laws(SIZES[0]).len(),
            "one order at every size"
        );
    }
}

#[test]
fn readings_that_meet_every_law_are_passed() {
    let failures = judged_rows(rows);
    assert!(failures.is_empty(), "{failures:?}");
    let failures = judged_notes(notes);
    assert!(failures.is_empty(), "{failures:?}");
}

/// Seed: a one-row reply whose work grows with the rows at its last target alone, and a
/// press that does at its middle one. The first target read whole passes both.
#[test]
fn a_law_broken_only_at_a_last_or_a_middle_target_is_refused() {
    for (seeded, name) in [
        (Op::One(usize::MAX), "reply-one-tail"),
        (Op::Press(usize::MAX / 2), "press-middle"),
        (Op::Remove(usize::MAX), "remove-tail"),
    ] {
        let read = |subject: Subject, op: Op, n: usize| {
            let mut turn = rows(subject, op, n);
            let target = match seeded {
                Op::One(_) => Op::One(n - 1),
                Op::Press(_) => Op::Press(n / 2),
                _ => Op::Remove(n - 1),
            };
            if subject == Subject::Rows && op.name(n) == target.name(n) {
                // Work a row, squared for the bulk law's twelve times per tenfold.
                *turn.bracket("turn", 0) += match seeded {
                    Op::Remove(_) => 40. * (n * n) as f64,
                    _ => 40. * n as f64,
                };
            }
            turn
        };
        let failures = judged_rows(read);
        assert!(!failures.is_empty(), "{name}: the seed is refused");
        assert!(failures.iter().all(|f| f.starts_with(name)), "{failures:?}");
        assert!(
            first_whole(read).is_empty(),
            "{name}: the first target is green"
        );
    }
}

/// Seed: an edit of a property of the rows' parent that reads every row, and no other
/// operation that does.
#[test]
fn a_parent_property_that_reads_its_rows_is_refused() {
    let failures = judged_rows(|subject, op, n| {
        let mut turn = rows(subject, op, n);
        if matches!(op, Op::Parent) {
            *turn.bracket("turn", 0) += 40. * n as f64;
        }
        turn
    });
    assert!(!failures.is_empty(), "the seed is refused");
    let named = |f: &String| f.starts_with("parent-property");
    assert!(failures.iter().all(named), "{failures:?}");
}

/// Seed: work that grows with the rows inside one bracket and stays within the flat bound
/// of the turn whole: an acknowledgement walk, a publication that visits every row, and
/// an input that reads them. The turn read whole passes each.
#[test]
fn a_law_broken_only_within_one_bracket_is_refused() {
    for (bracket, named) in [
        ("turn", "press-head input"),
        ("take", "press-head take 1 "),
        ("acknowledge", "press-head acknowledge"),
    ] {
        let read = || {
            press_head(move |turn, n| {
                // Half an instruction a row beside nine million in another bracket: under
                // the whole's bound at every size.
                let steady = if bracket == "turn" { "take" } else { "turn" };
                *turn.bracket(steady, 0) += 9_000_000.;
                *turn.bracket(bracket, 0) += 0.5 * n as f64;
            })
        };
        let failures = judged_rows(read());
        assert!(!failures.is_empty(), "{bracket}: the seed is refused");
        assert!(
            failures.iter().all(|f| f.starts_with(named)),
            "{failures:?}"
        );
        assert!(
            first_whole(read()).is_empty(),
            "{bracket}: the whole is green"
        );
    }
    // The same within one of Notes' turns: the typed character's acknowledgement.
    let failures = judged_notes(|which, n| {
        let mut turn = notes(which, n);
        if which == 5 {
            *turn.bracket("turn", 0) += 9_000_000.;
            *turn.bracket("acknowledge", 0) += 0.2 * n as f64;
        }
        turn
    });
    assert!(!failures.is_empty());
    assert!(
        failures
            .iter()
            .all(|f| f.starts_with("notes-type acknowledge")),
        "{failures:?}"
    );
}

/// Every publication attempt of a turn added together and divided by every node the turn
/// changes, as one bracket: what each attempt is judged without.
fn added(mut read: impl FnMut(Subject, Op, usize) -> Turn) -> Vec<String> {
    let reads: Vec<f64> = (SIZES.iter())
        .map(|&n| {
            let r = read(Subject::Rows, Op::Press(0), n).reading();
            let takes: f64 = r.attempts.iter().map(|a| a.instructions).sum();
            let changed: usize = r.attempts.iter().map(|a| a.changed).sum();
            takes / changed.max(1) as f64
        })
        .collect();
    judge("added", Law::Flat, &reads)
}

/// Seeds: one bad publication attempt among others. An empty take that doubles beside a
/// productive one, a blocked take that walks the rows, a second revision whose two nodes
/// cost more as the rows grow beside a first that changes every row, and a productive take
/// that does so beside an empty one. The attempts added together and divided by the turn's
/// changed nodes pass each.
#[test]
fn one_bad_publication_attempt_is_refused() {
    let seeds: [(&str, fn(&mut Turn, usize)); 4] = [
        ("press-head take 3 ", |turn, n| {
            *turn.bracket("take", 0) = 10_000.;
            *turn.bracket("take", 1) = if n == SIZES[0] { 100. } else { 200. };
        }),
        ("press-head blocked take 2 ", |turn, n| {
            *turn.bracket("take", 0) = 10_000.;
            *turn.bracket(BLOCKED, 0) += 0.02 * n as f64;
        }),
        ("press-head take 3 ", |turn, n| {
            let second = [(BLOCKED, 60.), ("acknowledge", 500.), ("take", 100.)];
            turn.phases.extend(second);
            turn.changes = vec![2 * n, 0, 2, 0, 0];
            *turn.bracket("turn", 0) = 1e9;
            *turn.bracket("take", 0) = 2_000. * n as f64;
            *turn.bracket("take", 1) = 4_000. + 10. * n as f64;
        }),
        ("press-head take 1 ", |turn, n| {
            *turn.bracket("take", 0) = 1_000. + 0.05 * n as f64;
            *turn.bracket("take", 1) = 9_000.;
        }),
    ];
    for (named, seed) in seeds {
        let failures = judged_rows(press_head(seed));
        assert!(!failures.is_empty(), "{named}: the seed is refused");
        assert!(
            failures.iter().all(|f| f.starts_with(named)),
            "{named}: {failures:?}"
        );
        let added = added(press_head(seed));
        assert!(added.is_empty(), "{named}: {added:?}");
    }
}

/// Seeds: an attempt made at one size and not at another, and a driver that takes nothing
/// before the acknowledgement.
#[test]
fn an_attempt_left_out_is_refused() {
    let more = press_head(|turn, n| {
        if n == SIZES[3] {
            turn.phases.push(("take", 100.));
            turn.changes.push(0);
        }
    });
    let failures = judged_rows(more);
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(failures[0].starts_with("press-head take: 3 attempts"));
    // A target out of a windowed list's view publishes nothing, where the first size's does;
    // a target every size shows does, and an attempt a size makes beside the first's is
    // another.
    let failures = judged_rows(press_head(publishes_nothing));
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(failures[0].starts_with("press-head take: 3 attempts at 10 and 1 at 100"));
    let failures = judged_rows(reply_middle(Subject::Window, publishes_nothing));
    assert!(failures.is_empty(), "{failures:?}");
    let failures = judged_rows(reply_middle(Subject::List, publishes_nothing));
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(failures[0].starts_with("list-reply-one-middle take: 3 attempts"));
    let more = reply_middle(Subject::Window, |turn, n| {
        publishes_nothing(turn, n);
        if n > SIZES[0] {
            turn.phases.push(("take", 100.));
            turn.changes.push(0);
        }
    });
    let failures = judged_rows(more);
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(failures[0].starts_with("window-reply-one-middle take: 3 attempts"));
    let unblocked = press_head(|turn, _| {
        turn.phases.retain(|p| p.0 != BLOCKED);
        turn.changes.remove(1);
    });
    let failures = judged_rows(unblocked);
    assert_eq!(failures.len(), SIZES.len(), "{failures:?}");
    let named = |f: &String| f.contains("0 blocked takes beside 1 revisions");
    assert!(failures.iter().all(named), "{failures:?}");
}

/// The drivers the command reads through make a blocked take before each acknowledgement
/// and record each attempt with its own changed nodes.
#[test]
fn the_drivers_record_each_attempt() {
    let blocked = Options {
        blocked: true,
        ..Options::default()
    };
    let rows = decode(product::rows::BYTES);
    let press =
        |o: &Options<_>| rows_op_with(product::rows::core(&rows), 10, Op::Press(0), |_| (), o);
    let labels = |s: &exact_engine_cost::Sample| -> Vec<String> {
        s.phases.iter().map(|p| p.0.clone()).collect()
    };
    let s = press(&blocked);
    let turn = ["press", "take", APPLICATION, BLOCKED, "acknowledge", "take"];
    assert_eq!(labels(&s), turn);
    assert_eq!(s.publications, [s.changed, 0, 0]);
    assert!(s.changed > 0, "the press changes a node");
    let s = press(&Options::default());
    assert_eq!(
        labels(&s),
        ["press", "take", APPLICATION, "acknowledge", "take"]
    );
    assert_eq!(s.publications, [s.changed, 0]);
}

/// Seed: a reply whose decoder fits its allowance and whose publication reads every row
/// for its one changed node, and a bulk operation with one quadratic bracket.
#[test]
fn a_publication_or_a_bulk_bracket_that_outgrows_its_law_is_refused() {
    let failures = judged_rows(|subject, op, n| {
        let mut turn = rows(subject, op, n);
        if subject == Subject::Window && matches!(op, Op::One(0)) {
            *turn.bracket("take", 0) += 30. * n as f64;
        }
        if subject == Subject::Rows && matches!(op, Op::All) {
            *turn.bracket("acknowledge", 0) = 0.05 * (n * n) as f64;
        }
        // A bulk operation's empty take answers to the flat bound.
        if subject == Subject::Rows && matches!(op, Op::Move) {
            *turn.bracket("take", 1) *= n as f64;
        }
        turn
    });
    let named = |prefix: &str| failures.iter().any(|f| f.starts_with(prefix));
    assert!(named("window-reply-one-head take 1 "), "{failures:?}");
    assert!(named("reply-all acknowledge"), "{failures:?}");
    assert!(named("move-head-to-tail take 3 "), "{failures:?}");
}

/// Seed (`extra_linear_row_work`): 600 extra instructions per unchanged row hides under
/// the legacy 123/122 insns/B allowance (where the calibrated decoder takes ~85 insns/B),
/// so the legacy residual clamps at 1 and passes, while the calibrated decoder envelope
/// refuses it unconditionally.
#[test]
fn calibrated_envelope_refuses_extra_linear_row_work_hidden_under_legacy_allowance() {
    use exact_core_cost::calibrate::judge_calibrated;
    let body_bytes = |n: usize| 32 * n;
    let envelopes: Vec<f64> = SIZES.iter().map(|&n| 85. * body_bytes(n) as f64).collect();
    let clean: Vec<Reading> = SIZES
        .iter()
        .zip(&envelopes)
        .map(|(&n, &env)| Reading {
            work: env + 100_000.,
            input: env + 95_000.,
            attempts: vec![
                Attempt {
                    instructions: 4_000.,
                    changed: 2,
                    blocked: false,
                },
                Attempt {
                    instructions: 60.,
                    changed: 0,
                    blocked: true,
                },
                Attempt {
                    instructions: 100.,
                    changed: 0,
                    blocked: false,
                },
            ],
            acknowledge: 500.,
            revisions: 1,
            bytes: body_bytes(n),
        })
        .collect();
    assert!(judge_calibrated("reply-one-middle", &clean, &envelopes).is_empty());

    // Inject 600 insns/row of extra linear work: total at N=10,000 is ~33.3M, still well
    // below the legacy 123 * 320,000 = 39.36M allowance, so legacy brackets pass it!
    let seeded: Vec<Reading> = clean
        .iter()
        .zip(SIZES)
        .map(|(r, n)| Reading {
            work: r.work + 600. * n as f64,
            input: r.input + 600. * n as f64,
            ..r.clone()
        })
        .collect();
    let legacy = brackets("reply-one-middle", Law::Residual, DECODE, &seeded, true);
    assert!(
        legacy.is_empty(),
        "extra_linear_row_work must hide under legacy 123 insns/B allowance: {legacy:?}"
    );
    let calibrated = judge_calibrated("reply-one-middle", &seeded, &envelopes);
    assert!(
        !calibrated.is_empty(),
        "calibrated envelope must refuse extra_linear_row_work"
    );
}

/// Seed (`same_height_title_dirties_list`): a flat layout-only reading passes 1.25x,
/// whereas one that dirties the list scales with N and is refused.
#[test]
fn layout_only_law_refuses_same_height_edit_that_dirties_the_list() {
    use exact_core_cost::calibrate::judge_layout_only;
    assert!(judge_layout_only("rows-title-edit", &[8_000., 8_400., 8_900., 9_500.]).is_empty());
    let refused = judge_layout_only("rows-title-edit", &[8_000., 45_000., 420_000., 4_100_000.]);
    assert_eq!(refused.len(), 3, "{refused:?}");
}
