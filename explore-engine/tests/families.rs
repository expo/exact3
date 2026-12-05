// The family table reads the search outcomes and the declared records only.
#[allow(dead_code)]
#[macro_use]
#[path = "support/findings.rs"]
mod records;
#[path = "support/scan.rs"]
mod scan;
#[allow(dead_code)]
#[path = "search/support.rs"]
mod support;
#[path = "families/tally.rs"]
mod tally;

use exact_explore_engine::Harness;
use exact_explore_engine::Prepared;
use exact_model::{
    Call, Command, Completion, DoorSubject, Life, OwnerKind, Status, SyncCall, Verdict,
    fixtures::Fixture,
};
use records::{Finding, alphabet, call, create, family, life, reply};
use scan::{Tests, scan, tests};
use std::collections::{BTreeMap, BTreeSet};
use std::{fs, time::Instant};
use support::{Corpus, LastStep, Outcome};
use tally::{Table, Tally, tally};

fn measure() -> Vec<(Fixture, Outcome)> {
    std::thread::scope(|scope| {
        let runs: Vec<_> = Fixture::ALL
            .into_iter()
            .map(|app| {
                scope.spawn(move || {
                    let prepared = Prepared::compile(app).unwrap();
                    let harness = Harness::new(&prepared).unwrap();
                    let corpus = Corpus {
                        harness: &harness,
                        app,
                    };
                    let outcomes = corpus.search().outcomes;
                    outcomes.into_iter().map(move |run| (app, run))
                })
            })
            .collect();
        runs.into_iter()
            .flat_map(|run| run.join().unwrap())
            .collect()
    })
}

#[derive(Clone, Copy, Debug)]
enum Reach {
    /// The adapter drives the family's step at the boundary; the named test drives it.
    Built(&'static str),
    /// Taken, with the step supplying only the model witness, for the adapter's reason.
    Witness(&'static str),
    /// The adapter takes no step of this family; its gaps say why.
    Refused,
    /// The explorer's shared alphabet generates no command of this family.
    Unreached(&'static str),
}

#[derive(Clone, Copy, Debug)]
enum State {
    /// A declared difference pinned against both sides by the named test, for
    /// the fixtures the records list.
    Contracted {
        records: &'static [&'static str],
        test: &'static str,
    },
    /// Not reached: the adapter refuses the cell, and the text says what no
    /// run of this table shows. Counted at the foot of the table.
    Open(&'static str),
}

#[derive(Clone, Copy, Debug)]
struct Gap {
    lacks: &'static str,
    /// Empty covers every fixture.
    fixtures: &'static [Fixture],
    state: State,
}

#[derive(Clone, Copy, Debug)]
struct Row {
    family: &'static str,
    reach: Reach,
    gaps: &'static [Gap],
    /// The adapter's reasons for a last step of the family that supplied only
    /// the witness, each with its fixtures (empty covers every fixture).
    witnesses: &'static [(&'static str, &'static [Fixture])],
    /// Records of `findings.toml` that account for the family's differences.
    findings: &'static [&'static str],
}

use Fixture as F;
use Reach::{Built, Refused, Unreached, Witness};
use State::{Contracted, Open};

const SEARCH: &str = "ten_counterparts_at_runner_bounds";
const PRESSES: &str = "fixture_controls_take_the_representable_families";
const SHARED: &str = "the shared alphabet (exact-explore search) generates no such command";
const SCHEDULE: &str = "command supplies only the schedule witness";
const HIDING: &str = "hiding the sender cannot retire or inactivate its root-owned work";
/// The fixture's authored `retire` sets `primary = none`, so hiding the
/// sender cancels the root-owned stream on the engine's side, where the model
/// refuses the stream's delivery to its gone or inactive owner.
const STREAM_HIDING: Gap = Gap {
    lacks: HIDING,
    fixtures: &[F::Subscription],
    state: Contracted {
        records: &["hidden-sender-cancels-root-stream"],
        test: "a_stream_under_a_paused_or_hidden_sender",
    },
};
const SUSPENDED_VISIBILITY: Gap = Gap {
    lacks: "a fixture control is a press, which a suspended session queues until resume",
    fixtures: &[],
    state: Contracted {
        records: &["visibility-waits-for-resume"],
        test: "visibility_waits_for_resume",
    },
};
const SUSPENDED_DROP: Gap = Gap {
    lacks: "no host cancellation door",
    fixtures: &[],
    state: Contracted {
        records: &["drop-while-suspended"],
        test: "drop_while_suspended_keeps_the_ticket",
    },
};
const QUEUED: &str = "fixture visibility cannot overtake queued presses";
const RELOAD: &str = "Engine has no code reload preserving state and advancing generation";
const STREAM: &str = "the completion door has no numbered stream receiver";
const PAUSE: &str = "Engine has no entry to pause one owner";
// The adapter's reasons for a step it takes as the witness only.
const NO_HOST: &str = "no live engine receiver";
const ENDED_OTHER: &str = "no live engine receiver, and the model answers other than Ended";
const NO_CONTROL: &str = "no shown control for that owner";
const UNCHANGED: &str = "no change to a fixture sender's visibility";
const NO_SENDER: &str = "no fixture sender";
const NO_TICKET: &str = "no retained issued capability for this ticket";
const SETTLED: &str = "issued call has already settled";
const NO_HELD: &str = "no held work for the authored cancellation";
const SPENT_ARM: &str = "the arm has already retired";
/// LLP 1172.005 E4: posted input neither refuses nor overtakes earlier posts.
const WAITS: State = Contracted {
    records: &["posted-input-waits-behind-queued-presses"],
    test: "a_refusal_and_a_hiding_wait_behind_a_queued_press",
};

const ROWS: &[Row] = &[
    Row {
        family: "Call Posted",
        reach: Built(PRESSES),
        gaps: &[],
        witnesses: &[
            (NO_HOST, &[]),
            (
                NO_CONTROL,
                &[
                    F::Counter,
                    F::RetiredReply,
                    F::Overlap,
                    F::Subscription,
                    F::Timer,
                    F::Durable,
                    F::RefusedCommit,
                    F::Unrecoverable,
                    F::DurableOrdered,
                ],
            ),
        ],
        findings: &[support::press::CAPACITY],
    },
    Row {
        family: "Call Sync Press",
        reach: Built(PRESSES),
        gaps: &[Gap {
            lacks: records::UNREPLAYED,
            fixtures: &[],
            state: WAITS,
        }],
        witnesses: &[(NO_HOST, &[F::Counter]), (NO_CONTROL, &[F::Counter])],
        findings: &[support::press::CAPACITY, support::press::SYNC_GAP],
    },
    Row {
        family: "Call Sync Boot",
        reach: Unreached(SHARED),
        gaps: &[],
        witnesses: &[],
        findings: &[],
    },
    Row {
        family: "Call Sync PlanSwap",
        reach: Unreached(SHARED),
        gaps: &[],
        witnesses: &[],
        findings: &[],
    },
    Row {
        family: "Call Sync Resize",
        reach: Unreached(SHARED),
        gaps: &[],
        witnesses: &[],
        findings: &[],
    },
    Row {
        family: "Call Sync Agent",
        reach: Unreached(SHARED),
        gaps: &[],
        witnesses: &[],
        findings: &[],
    },
    Row {
        family: "Drain",
        reach: Built(PRESSES),
        gaps: &[],
        witnesses: &[(NO_HOST, &[])],
        findings: &[],
    },
    Row {
        family: "Deliver",
        reach: Built(PRESSES),
        gaps: &[
            Gap {
                lacks: STREAM,
                fixtures: &[F::Subscription],
                state: Contracted {
                    records: &["ordered-stream-message"],
                    test: "ordered_stream_messages_have_no_numbered_receiver",
                },
            },
            Gap {
                lacks: "fixture timer payload configuration cannot overtake queued presses",
                fixtures: &[F::Timer],
                state: WAITS,
            },
        ],
        witnesses: &[
            (ENDED_OTHER, &[]),
            (
                NO_HOST,
                &[
                    F::RetiredReply,
                    F::MutationRefetch,
                    F::Overlap,
                    F::Subscription,
                    F::Timer,
                    F::Durable,
                    F::Unrecoverable,
                    F::DurableOrdered,
                ],
            ),
            (
                NO_TICKET,
                &[
                    F::RetiredReply,
                    F::Overlap,
                    F::Timer,
                    F::Durable,
                    F::Unrecoverable,
                ],
            ),
        ],
        findings: &[
            "spent-reply-after-its-sender-retires",
            "timer-drop-uses-owner-refusal",
            "spent-timer-uses-owner-refusal",
            "inactive-timer-uses-owner-refusal",
        ],
    },
    Row {
        family: "ForeignDelivery",
        reach: Built(SEARCH),
        gaps: &[],
        witnesses: &[(NO_HOST, &[]), (ENDED_OTHER, &[])],
        findings: &[],
    },
    Row {
        family: "Delay",
        reach: Witness(SCHEDULE),
        gaps: &[],
        witnesses: &[(NO_HOST, &[]), (ENDED_OTHER, &[])],
        findings: &[],
    },
    Row {
        family: "Drop",
        reach: Built(PRESSES),
        gaps: &[
            Gap {
                lacks: "authored cancellation cannot overtake earlier queued presses",
                fixtures: &[],
                state: WAITS,
            },
            SUSPENDED_DROP,
        ],
        witnesses: &[
            (ENDED_OTHER, &[]),
            (
                SETTLED,
                &[
                    F::RetiredReply,
                    F::MutationRefetch,
                    F::Overlap,
                    F::Subscription,
                    F::Durable,
                    F::Unrecoverable,
                    F::DurableOrdered,
                ],
            ),
            (
                NO_HELD,
                &[
                    F::RetiredReply,
                    F::Overlap,
                    F::Subscription,
                    F::Timer,
                    F::Durable,
                    F::Unrecoverable,
                ],
            ),
            (
                NO_HOST,
                &[
                    F::RetiredReply,
                    F::MutationRefetch,
                    F::Overlap,
                    F::Subscription,
                    F::Timer,
                    F::Durable,
                    F::Unrecoverable,
                    F::DurableOrdered,
                ],
            ),
            (SPENT_ARM, &[F::Timer]),
        ],
        findings: &[],
    },
    Row {
        family: "Retire",
        reach: Built(SEARCH),
        gaps: &[
            Gap {
                lacks: HIDING,
                fixtures: &[
                    F::RetiredReply,
                    F::Overlap,
                    F::MutationRefetch,
                    F::RefusedCommit,
                ],
                state: Contracted {
                    records: RETIRED_RECORDS,
                    test: "removing_a_sender_leaves_root_replies_live",
                },
            },
            STREAM_HIDING,
            SUSPENDED_VISIBILITY,
            Gap {
                lacks: QUEUED,
                fixtures: &[],
                state: WAITS,
            },
        ],
        witnesses: &[
            (
                UNCHANGED,
                &[
                    F::Counter,
                    F::Overlap,
                    F::Timer,
                    F::Durable,
                    F::RefusedCommit,
                    F::Unrecoverable,
                    F::DurableOrdered,
                ],
            ),
            (
                NO_SENDER,
                &[
                    F::Counter,
                    F::RetiredReply,
                    F::Overlap,
                    F::Subscription,
                    F::Timer,
                    F::Durable,
                    F::RefusedCommit,
                    F::Unrecoverable,
                ],
            ),
            (NO_HOST, &[]),
        ],
        findings: &[],
    },
    Row {
        family: "Life Active",
        reach: Built(SEARCH),
        gaps: &[SUSPENDED_VISIBILITY],
        witnesses: &[
            (UNCHANGED, &[]),
            (
                NO_SENDER,
                &[
                    F::Counter,
                    F::RetiredReply,
                    F::Overlap,
                    F::Subscription,
                    F::Timer,
                    F::Durable,
                    F::RefusedCommit,
                    F::Unrecoverable,
                ],
            ),
            (NO_HOST, &[]),
        ],
        findings: &[],
    },
    Row {
        family: "Life HiddenKept",
        reach: Built(SEARCH),
        gaps: &[SUSPENDED_VISIBILITY],
        witnesses: &[
            (UNCHANGED, &[]),
            (
                NO_SENDER,
                &[
                    F::Counter,
                    F::RetiredReply,
                    F::Overlap,
                    F::Subscription,
                    F::Timer,
                    F::Durable,
                    F::Unrecoverable,
                ],
            ),
            (NO_HOST, &[]),
        ],
        findings: &[],
    },
    Row {
        family: "Life HiddenPaused",
        reach: Witness(NO_HOST),
        gaps: &[
            Gap {
                lacks: PAUSE,
                fixtures: &[F::RetiredReply, F::MutationRefetch, F::Overlap, F::Timer],
                state: Contracted {
                    records: &["owner-pause"],
                    test: "owner_pause_holds_child_replies_only_in_the_model",
                },
            },
            Gap {
                lacks: PAUSE,
                fixtures: &[F::Subscription],
                state: Contracted {
                    records: &["stream-under-paused-sender"],
                    test: "a_stream_under_a_paused_or_hidden_sender",
                },
            },
            Gap {
                lacks: PAUSE,
                fixtures: &[
                    F::Counter,
                    F::RefusedCommit,
                    F::Durable,
                    F::Unrecoverable,
                    F::DurableOrdered,
                ],
                state: Contracted {
                    records: &["owner-pause-without-child-work"],
                    test: "owner_pause_fixtures_without_issued_child_replies",
                },
            },
        ],
        witnesses: &[],
        findings: &[],
    },
    Row {
        family: "Life Inactive",
        reach: Built(SEARCH),
        gaps: &[
            Gap {
                lacks: HIDING,
                fixtures: &[
                    F::RetiredReply,
                    F::MutationRefetch,
                    F::Overlap,
                    F::RefusedCommit,
                ],
                state: Contracted {
                    records: &[
                        "inactive-sender-leaves-root-call",
                        "inactive-sender-leaves-pressed-root-call",
                    ],
                    test: "removing_a_sender_leaves_root_replies_live",
                },
            },
            STREAM_HIDING,
            SUSPENDED_VISIBILITY,
            Gap {
                lacks: QUEUED,
                fixtures: &[],
                state: WAITS,
            },
        ],
        witnesses: &[
            (
                UNCHANGED,
                &[
                    F::Counter,
                    F::Overlap,
                    F::Timer,
                    F::Durable,
                    F::RefusedCommit,
                    F::Unrecoverable,
                    F::DurableOrdered,
                ],
            ),
            (
                NO_SENDER,
                &[
                    F::Counter,
                    F::Overlap,
                    F::Subscription,
                    F::Timer,
                    F::RefusedCommit,
                ],
            ),
            (NO_HOST, &[]),
        ],
        findings: &[],
    },
    Row {
        family: "Life Retired",
        reach: Unreached(SHARED),
        gaps: &[],
        witnesses: &[],
        findings: &[],
    },
    Row {
        family: "Create Session",
        reach: Unreached(SHARED),
        gaps: &[],
        witnesses: &[],
        findings: &[],
    },
    Row {
        family: "Create Visit",
        reach: Witness(SCHEDULE),
        gaps: &[],
        witnesses: &[(NO_HOST, &[])],
        findings: &[],
    },
    Row {
        family: "Create Component",
        reach: Witness(SCHEDULE),
        gaps: &[],
        witnesses: &[(NO_HOST, &[])],
        findings: &[],
    },
    Row {
        family: "Create Argument",
        reach: Witness("fixture owner creation is a witness step"),
        gaps: &[],
        witnesses: &[],
        findings: &[],
    },
    Row {
        family: "Suspend",
        reach: Built("session_suspension_schedule_and_control_agree"),
        gaps: &[],
        witnesses: &[(NO_HOST, &[])],
        findings: &[],
    },
    Row {
        family: "Resume",
        reach: Built("session_suspension_schedule_and_control_agree"),
        gaps: &[],
        witnesses: &[(NO_HOST, &[])],
        findings: &[],
    },
    Row {
        family: "Reload",
        reach: Witness(NO_HOST),
        gaps: &[
            Gap {
                lacks: RELOAD,
                fixtures: &[F::Timer],
                state: Contracted {
                    records: &["armed-timer-reload"],
                    test: "armed_timer_reload_has_no_live_plan_replacement_input",
                },
            },
            Gap {
                lacks: RELOAD,
                fixtures: &[
                    F::Counter,
                    F::RetiredReply,
                    F::MutationRefetch,
                    F::Overlap,
                    F::Subscription,
                    F::Durable,
                    F::RefusedCommit,
                    F::Unrecoverable,
                    F::DurableOrdered,
                ],
                state: Contracted {
                    records: &["reload-has-no-engine-input"],
                    test: "a_live_reload_is_refused_unchanged_on_every_fixture",
                },
            },
        ],
        witnesses: &[],
        findings: &[],
    },
    Row {
        family: "RefuseNext",
        reach: Witness(SCHEDULE),
        gaps: &[Gap {
            lacks: "a fixture refusal must be chosen before its press is posted",
            fixtures: &[],
            state: WAITS,
        }],
        witnesses: &[(NO_HOST, &[])],
        findings: &[],
    },
    Row {
        family: "End",
        reach: Witness("host destruction has no engine entry"),
        gaps: &[],
        witnesses: &[(NO_HOST, &[])],
        findings: &[],
    },
    Row {
        family: "Restore",
        reach: Built("durable_reload_and_checkpoint_import_pin_the_model_and_boundary"),
        gaps: &[],
        witnesses: &[(SCHEDULE, &[])],
        findings: &[
            "cold-restore-loses-primary-durable-work",
            "cold-restore-loses-secondary-durable-work",
        ],
    },
    Row {
        family: "RestoreFrom",
        reach: Refused,
        gaps: &[Gap {
            lacks: "Engine has no durable checkpoint import",
            fixtures: &[],
            state: Contracted {
                records: &["durable-checkpoint-import"],
                test: "durable_reload_and_checkpoint_import_pin_the_model_and_boundary",
            },
        }],
        witnesses: &[],
        findings: &[],
    },
];

const RETIRED_RECORDS: &[&str] = &[
    "retired-sender-leaves-root-call",
    "retired-sender-leaves-second-root-call",
    "retired-sender-leaves-pressed-root-call",
];

/// Declared differences: the rows of `findings.toml` that pin both sides, and
/// the fixtures each lists.
fn contracts() -> BTreeMap<String, Vec<Fixture>> {
    let rows = records::contracts()
        .into_iter()
        .chain(records::comparisons());
    rows.map(|row| (row.name, row.fixtures)).collect()
}

/// What the table is judged against.
#[derive(Clone, Copy)]
struct Inputs<'a> {
    alphabet: &'a [(&'static str, Command)],
    family: fn(&Command) -> &'static str,
    rows: &'a [Row],
    table: &'a Table,
    tests: &'a Tests,
    contracts: &'a BTreeMap<String, Vec<Fixture>>,
    findings: &'a [Finding],
    cells: &'a Cells,
    suspended_drops: &'a BTreeMap<(String, u16), usize>,
}

fn suspended_drop_refusals() -> BTreeMap<(String, u16), usize> {
    Fixture::ALL
        .into_iter()
        .map(|app| {
            let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
            let mut engine = harness.subject(exact_model::PressMode::Posted);
            for step in app.setup().into_iter().chain([Command::Suspend]) {
                engine.try_step(step).unwrap();
            }
            let refusal = engine
                .try_step(Command::Drop(1))
                .expect_err("suspended Drop must be refused");
            assert_eq!(refusal.lacks, SUSPENDED_DROP.lacks, "{app:?}");
            ((refusal.lacks, app as u16), 1)
        })
        .collect()
}

/// The verdicts, model then engine, at each measured failure's last step.
type Cells = BTreeMap<(u16, Vec<String>), String>;

fn cell_key(app: Fixture, failing: &[Command]) -> (u16, Vec<String>) {
    (app as u16, failing.iter().map(Command::to_text).collect())
}

fn cells(table: &Table) -> Cells {
    let mut harnesses = BTreeMap::new();
    let mut cells = Cells::new();
    for (_, app, failing) in table.values().flat_map(|tally| &tally.failed) {
        let harness = harnesses
            .entry(*app as u16)
            .or_insert_with(|| Harness::new(&Prepared::compile(*app).unwrap()).unwrap());
        let pair =
            records::verdict_pair(harness, *app, exact_model::PressMode::Synchronous, failing);
        if let Some(pair) = pair {
            cells.insert(cell_key(*app, failing), pair);
        }
    }
    cells
}

fn cell<'a>(inputs: Inputs<'a>, app: Fixture, failing: &[Command]) -> &'a str {
    inputs
        .cells
        .get(&cell_key(app, failing))
        .map_or("not replayed", String::as_str)
}

fn refusals(inputs: Inputs) -> Vec<String> {
    let mut errors = vec![];
    let mut families = BTreeSet::new();
    for (name, command) in inputs.alphabet {
        let classified = (inputs.family)(command);
        if classified != *name {
            errors.push(format!("{name}: its alphabet command is of {classified}"));
        }
        if !families.insert(*name) {
            errors.push(format!("{name}: two arms of the match name it"));
        }
    }
    families.extend(inputs.table.keys().copied());
    let named: BTreeMap<_, _> = inputs.rows.iter().map(|row| (row.family, row)).collect();
    if named.len() != inputs.rows.len() {
        errors.push("a family has two rows".into());
    }
    for family in &families {
        if !named.contains_key(family) {
            errors.push(format!("{family}: family without a row"));
        }
    }
    for row in inputs.rows {
        errors.extend(row_refusals(row, &families, inputs));
    }
    errors
}

fn row_refusals(row: &Row, families: &BTreeSet<&str>, inputs: Inputs) -> Vec<String> {
    let mut errors = vec![];
    let name = row.family;
    if !families.contains(name) {
        errors.push(format!("{name}: names no family of the model's Command"));
    }
    let empty = Tally::default();
    let tally = inputs.table.get(name).unwrap_or(&empty);
    let mut named_tests = vec![];
    match row.reach {
        Built(_) if tally.driven == 0 => errors.push(format!(
            "{name}: BUILT, but the adapter drove none of its {} schedules",
            tally.contain
        )),
        Built(test) => named_tests.push(test),
        Witness(reason) if !tally.witness.keys().any(|(why, _)| *why == reason) => {
            errors.push(format!("{name}: the adapter does not state `{reason}`"));
        }
        Witness(_) if tally.driven > 0 => errors.push(format!(
            "{name}: WITNESS, but the adapter drove {} of its last steps",
            tally.driven
        )),
        Refused if tally.taken > 0 => errors.push(format!(
            "{name}: REFUSED, but the adapter took {} of its steps",
            tally.taken
        )),
        Refused if tally.lacks.is_empty() || row.gaps.is_empty() => {
            errors.push(format!("{name}: REFUSED, but no refusal of it is measured"));
        }
        Unreached(_) if tally.contain > 0 => {
            errors.push(format!("{name}: {} schedules reach it", tally.contain));
        }
        Witness("") | Unreached("") => errors.push(format!("{name}: no reason stated")),
        Witness(_) | Refused | Unreached(_) => {}
    }
    if matches!(row.reach, Witness(NO_HOST)) && tally.live > 0 {
        errors.push(format!(
            "{name}: WITNESS of an ended host, but the adapter took {} of its steps with a live host",
            tally.live
        ));
    }
    for gap in row.gaps {
        let Contracted { records, test } = gap.state else {
            if matches!(gap.state, Open("")) {
                errors.push(format!("{name}: OPEN gap `{}` says nothing", gap.lacks));
            }
            continue;
        };
        named_tests.push(test);
        for record in records {
            if !inputs.contracts.contains_key(*record) {
                errors.push(format!("{name}: CONTRACTED record `{record}` is absent"));
            }
        }
    }
    for test in named_tests {
        match inputs.tests.get(test) {
            None => errors.push(format!("{name}: no test named `{test}`")),
            Some(Some(why)) => errors.push(format!("{name}: test `{test}` {why}")),
            Some(None) => {}
        }
    }
    let direct = inputs.suspended_drops.iter().filter(|_| name == "Drop");
    for ((lacks, app), count) in tally.lacks.iter().chain(&tally.unreplayed).chain(direct) {
        let app = Fixture::from_id(*app).unwrap();
        let covering: Vec<_> = row
            .gaps
            .iter()
            .filter(|gap| {
                gap.lacks == lacks && (gap.fixtures.is_empty() || gap.fixtures.contains(&app))
            })
            .collect();
        match covering[..] {
            [] => errors.push(format!(
                "{name}: {count} {app:?} schedules lack `{lacks}`, in no state"
            )),
            [Gap { state: Open(_), .. }] => {}
            [gap] => {
                let Contracted { records, .. } = gap.state else {
                    unreachable!()
                };
                let listed: Vec<Fixture> = records
                    .iter()
                    .filter_map(|record| inputs.contracts.get(*record))
                    .flatten()
                    .copied()
                    .collect();
                if !listed.contains(&app) {
                    errors.push(format!(
                        "{name}: {count} {app:?} schedules lack `{lacks}`, CONTRACTED by {records:?}, which list {listed:?}"
                    ));
                }
            }
            _ => errors.push(format!(
                "{name}: {app:?} `{lacks}` has {} states",
                covering.len()
            )),
        }
    }
    for ((reason, app), count) in &tally.witness {
        let app = Fixture::from_id(*app).unwrap();
        let stated = matches!(row.reach, Witness(why) if why == *reason);
        let named = row.witnesses.iter().any(|(why, fixtures)| {
            why == reason && (fixtures.is_empty() || fixtures.contains(&app))
        });
        if !stated && !named {
            errors.push(format!(
                "{name}: {count} {app:?} schedules end in a witness step, `{reason}`, not named on the row"
            ));
        }
    }
    for finding in row.findings {
        if !inputs.findings.iter().any(|row| row.name == *finding) {
            errors.push(format!(
                "{name}: finding `{finding}` is not in findings.toml"
            ));
        }
    }
    let mut unrecorded = BTreeMap::<(&str, u16), usize>::new();
    for (law, app, failing) in &tally.failed {
        let recorded = inputs.findings.iter().any(|finding| {
            row.findings.contains(&finding.name.as_str())
                && finding.records_cell(name, *app, law, cell(inputs, *app, failing), failing)
        });
        if !recorded {
            *unrecorded.entry((law, *app as u16)).or_default() += 1;
        }
    }
    for ((law, app), count) in unrecorded {
        let app = Fixture::from_id(app).unwrap();
        errors.push(format!(
            "{name}: {count} {app:?} schedules fail {law}, and no finding named on the row matches"
        ));
    }
    errors
}

fn print(inputs: Inputs) {
    let empty = Tally::default();
    for (family, _) in inputs.alphabet {
        let t = inputs.table.get(family).unwrap_or(&empty);
        let row = inputs.rows.iter().find(|row| row.family == *family);
        println!(
            "{family}: contain {}, matched {}, differ {}, not driven {}; steps taken {}; last step driven {}, witness {}, failed {}; {:?}",
            t.contain,
            t.matched,
            t.differs,
            t.refused,
            t.taken,
            t.driven,
            t.witness.values().sum::<usize>(),
            t.failed.len(),
            row.map(|row| row.reach)
        );
        let witness = t
            .witness
            .iter()
            .map(|((why, app), count)| ((why.to_string(), *app), count));
        let witness: BTreeMap<_, _> = witness.map(|(key, count)| (key, *count)).collect();
        for (heading, map) in [
            ("cannot take", &t.lacks),
            ("unreplayed", &t.unreplayed),
            ("witness", &witness),
        ] {
            let mut lacks = BTreeMap::<&str, (usize, Vec<(Fixture, usize)>)>::new();
            for ((reason, app), count) in map {
                let entry = lacks.entry(reason).or_default();
                entry.0 += count;
                entry.1.push((Fixture::from_id(*app).unwrap(), *count));
            }
            for (reason, (count, apps)) in lacks {
                println!("  {heading} {count} {apps:?}: {reason}");
            }
        }
        let mut failures = BTreeMap::<_, (usize, BTreeSet<&str>)>::new();
        for (law, app, failing) in &t.failed {
            let difference = cell(inputs, *app, failing);
            let entry = failures.entry((law, *app as u16, difference)).or_default();
            entry.0 += 1;
            let matching = inputs
                .findings
                .iter()
                .filter(|f| f.records_cell(family, *app, law, difference, failing));
            entry.1.extend(matching.map(|f| f.name.as_str()));
        }
        for ((law, app, difference), (count, names)) in failures {
            let app = Fixture::from_id(app).unwrap();
            println!("  failed {count} {app:?} {law} {difference}: findings {names:?}");
        }
        for gap in row.map_or(&[][..], |row| row.gaps) {
            println!("  {:?} {:?}: {:?}", gap.lacks, gap.fixtures, gap.state);
        }
    }
    let open = inputs.rows.iter().flat_map(|row| {
        let open = row.gaps.iter().filter(|gap| matches!(gap.state, Open(_)));
        open.map(|gap| (row.family, gap.lacks))
    });
    let open: Vec<_> = open.collect();
    println!("open gaps, refused and not reached: {}", open.len());
    for (family, lacks) in open {
        println!("  {family}: {lacks}");
    }
}

#[test]
fn every_model_transition_family_has_its_measured_state() {
    let started = Instant::now();
    let outcomes = measure();
    let measured = started.elapsed();
    let table = tally(&outcomes, family);
    let alphabet = alphabet();
    let (tests, contracts, findings) = (tests(), contracts(), records::findings());
    let cells = cells(&table);
    let suspended_drops = suspended_drop_refusals();
    println!("direct suspended Drop refusals: {}", suspended_drops.len());
    let inputs = Inputs {
        alphabet: &alphabet,
        family,
        rows: ROWS,
        table: &table,
        tests: &tests,
        contracts: &contracts,
        findings: &findings,
        cells: &cells,
        suspended_drops: &suspended_drops,
    };
    print(inputs);
    println!(
        "{} families, {} schedules, measured in {:.3}s",
        alphabet.len(),
        outcomes.len(),
        measured.as_secs_f64()
    );
    let errors = refusals(inputs);
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    // Subscription also holds a child's reply at the pause, but the completion door has no
    // numbered stream receiver, so its record is stream-under-paused-sender.
    let paused: Vec<_> = measure_child_replies(&outcomes)
        .into_iter()
        .filter(|&app| app != F::Subscription)
        .collect();
    assert_eq!(
        contracts["owner-pause"], paused,
        "fixtures with measured owner-pause refusals that hold a child's reply the engine can be offered"
    );
    seeds(inputs, &outcomes);
    println!("checked in {:.3}s", started.elapsed().as_secs_f64());
}

fn measure_child_replies(outcomes: &[(Fixture, Outcome)]) -> Vec<Fixture> {
    let mut counts = BTreeMap::new();
    for (app, outcome) in outcomes {
        let Outcome::Refused(commands, at, refusal) = outcome else {
            continue;
        };
        if refusal.lacks != PAUSE {
            continue;
        }
        let count = counts.entry(*app as u16).or_insert(0);
        let mut model = app.model();
        for command in &commands[..*at] {
            model.step(command.clone());
        }
        if model.step(commands[*at].clone()).verdict != Verdict::Accepted {
            continue;
        }
        if model.observe().capabilities.iter().any(|view| {
            let Status::Pending { next } = view.status else {
                return false;
            };
            let identity = &view.work.identity;
            identity.owner != 0
                && model
                    .clone()
                    .step(Command::Deliver {
                        ticket: identity.ticket,
                        completion: Completion {
                            sequence: next,
                            ..reply()
                        },
                    })
                    .verdict
                    == Verdict::OwnerPaused
        }) {
            *count += 1;
        }
    }
    let mut paused = vec![];
    for (app, count) in counts {
        let app = Fixture::from_id(app).unwrap();
        println!("owner pause {app:?}: {count} schedules hold a child's reply");
        if count > 0 {
            paused.push(app);
        }
    }
    paused
}

/// Each seed mutates what the table is judged against and must be refused for
/// its own reason, through the same `refusals`.
fn seeds(inputs: Inputs, outcomes: &[(Fixture, Outcome)]) {
    let refused = |inputs: Inputs, expected: Vec<String>| {
        let seeded = refusals(inputs);
        assert_eq!(seeded, expected);
        for line in seeded {
            println!("seed refused: {line}");
        }
    };
    let rows_with = |family: &str, change: &dyn Fn(&mut Row)| {
        let mut rows = ROWS.to_vec();
        change(rows.iter_mut().find(|row| row.family == family).unwrap());
        rows
    };
    let tally_of = |family: &str| inputs.table.get(family).unwrap();

    let mut contracts = inputs.contracts.clone();
    let record = "drop-while-suspended";
    let listed = contracts.get_mut(record).unwrap();
    listed.retain(|&app| app != F::Counter);
    let expected = format!(
        "Drop: 1 Counter schedules lack `{reason}`, CONTRACTED by {records:?}, which list {listed:?}",
        reason = SUSPENDED_DROP.lacks,
        records = [record],
    );
    refused(
        Inputs {
            contracts: &contracts,
            ..inputs
        },
        vec![expected],
    );

    // 1. A family added to the match, as a person adds one: an arm of the table
    // both `family` and `alphabet` are made from. The measurement then produces it.
    model_families!(seeded_family, seeded_alphabet;
        Command::Drop(ticket) if *ticket > 1 => "Drop Later", Command::Drop(2););
    let (table, alphabet) = (tally(outcomes, seeded_family), seeded_alphabet());
    assert!(table["Drop Later"].contain > 0);
    let seeded = Inputs {
        alphabet: &alphabet,
        family: seeded_family,
        table: &table,
        ..inputs
    };
    refused(seeded, vec!["Drop Later: family without a row".into()]);

    // 1. An alphabet command of another family than its arm names.
    let mut alphabet = inputs.alphabet.to_vec();
    alphabet
        .iter_mut()
        .find(|(name, _)| *name == "Drop")
        .unwrap()
        .1 = Command::Drain;
    let seeded = Inputs {
        alphabet: &alphabet,
        ..inputs
    };
    refused(
        seeded,
        vec!["Drop: its alphabet command is of Drain".into()],
    );

    // 1. A family the alphabet omits, with its row removed: the measured family still needs one.
    let alphabet = inputs
        .alphabet
        .iter()
        .filter(|(name, _)| *name != "Life HiddenPaused");
    let alphabet: Vec<_> = alphabet.cloned().collect();
    let rows: Vec<Row> = ROWS
        .iter()
        .copied()
        .filter(|row| row.family != "Life HiddenPaused")
        .collect();
    let seeded = Inputs {
        alphabet: &alphabet,
        rows: &rows,
        ..inputs
    };
    refused(
        seeded,
        vec!["Life HiddenPaused: family without a row".into()],
    );

    // 2. A contracted gap claimed for every fixture, while its records list four.
    let rows = rows_with("Retire", &|row| {
        let mut gaps = row.gaps.to_vec();
        gaps[0].fixtures = &[];
        gaps.retain(|gap| gap.lacks != HIDING || gap.fixtures.is_empty());
        row.gaps = Box::leak(gaps.into_boxed_slice());
    });
    let mut expected = vec![];
    let listed = [
        F::RetiredReply,
        F::MutationRefetch,
        F::Overlap,
        F::RefusedCommit,
    ];
    for ((lacks, app), count) in &tally_of("Retire").lacks {
        let app = Fixture::from_id(*app).unwrap();
        if lacks == HIDING && !listed.contains(&app) {
            expected.push(format!(
                "Retire: {count} {app:?} schedules lack `{HIDING}`, CONTRACTED by {RETIRED_RECORDS:?}, which list {listed:?}"
            ));
        }
    }
    // Subscription: its hiding with root-owned work is under its own stream record.
    assert_eq!(expected.len(), 1);
    refused(
        Inputs {
            rows: &rows,
            ..inputs
        },
        expected,
    );

    // 3. A built family whose schedules skip the shared laws, with no gap saying so.
    let rows = rows_with("Call Sync Press", &|row| row.gaps = &[]);
    let expected = tally_of("Call Sync Press")
        .unreplayed
        .iter()
        .map(|((lacks, app), count)| {
            let app = Fixture::from_id(*app).unwrap();
            format!("Call Sync Press: {count} {app:?} schedules lack `{lacks}`, in no state")
        });
    let expected: Vec<_> = expected.collect();
    assert!(!expected.is_empty());
    refused(
        Inputs {
            rows: &rows,
            ..inputs
        },
        expected,
    );

    // 4. A refused family the adapter takes: once before a later step, once
    // as the step that then fails a law. Neither is a schedule's last driven step.
    let mut taken: Vec<(Fixture, Outcome)> = vec![];
    let import = Command::RestoreFrom(Box::new(F::Durable.model().into_durable()));
    let import = [F::Durable.setup(), vec![Command::End, import]].concat();
    let then_drain = [import.clone(), vec![Command::Drain]].concat();
    taken.push((F::Durable, Outcome::Matched(then_drain, None, true)));
    let law = "AcceptedEffects".to_owned();
    taken.push((
        F::Durable,
        Outcome::Differs(import.clone(), law, import, LastStep::Driven),
    ));
    let all: Vec<_> = outcomes.iter().cloned().chain(taken).collect();
    let table = tally(&all, family);
    let seeded = Inputs {
        table: &table,
        ..inputs
    };
    refused(
        seeded,
        vec![
            "RestoreFrom: REFUSED, but the adapter took 2 of its steps".into(),
            "RestoreFrom: 1 Durable schedules fail AcceptedEffects, and no finding named on the row matches"
                .into(),
        ],
    );

    // 4. A live host's reload taken, last and driven, beside the ended host's
    // witness reloads: the reach names only an ended host's step.
    let live = [F::Timer.setup(), vec![Command::Reload]].concat();
    let all: Vec<_> = outcomes
        .iter()
        .cloned()
        .chain([(F::Timer, Outcome::Matched(live, None, true))])
        .collect();
    let table = tally(&all, family);
    refused(
        Inputs {
            table: &table,
            ..inputs
        },
        vec![
            "Reload: WITNESS, but the adapter drove 1 of its last steps".into(),
            "Reload: WITNESS of an ended host, but the adapter took 1 of its steps with a live host"
                .into(),
        ],
    );

    // 5. A measured law failure whose row names no finding.
    let rows = rows_with("Restore", &|row| row.findings = &[]);
    let mut expected = BTreeMap::<u16, usize>::new();
    for (_, app, _) in &tally_of("Restore").failed {
        *expected.entry(*app as u16).or_default() += 1;
    }
    let expected = expected.into_iter().map(|(app, count)| {
        let app = Fixture::from_id(app).unwrap();
        format!(
            "Restore: {count} {app:?} schedules fail DurableOnceOrUnknown, and no finding named on the row matches"
        )
    });
    refused(
        Inputs {
            rows: &rows,
            ..inputs
        },
        expected.collect(),
    );

    // 6. Named tests that the hourly unit does not run: ignored, under a `cfg`
    // the scanner cannot evaluate, and in a file whose declaration is under one.
    let dir = std::env::temp_dir().join(format!("families-scan-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let source = "#[test] #[ignore] fn ignored_probe() {}\n\
        #[cfg(any())] mod off { #[test] fn unbuilt_probe() {} }\n\
        #[cfg(any())] mod declared;";
    fs::write(dir.join("lib.rs"), source).unwrap();
    fs::write(
        dir.join("declared.rs"),
        "#[test] fn declared_off_probe() {}",
    )
    .unwrap();
    let mut tests = inputs.tests.clone();
    scan(&dir.join("lib.rs"), true, None, &mut tests);
    fs::remove_dir_all(&dir).unwrap();
    let mut rows = rows_with("Suspend", &|row| row.reach = Built("ignored_probe"));
    for (family, test) in [("Resume", "unbuilt_probe"), ("Drain", "declared_off_probe")] {
        rows.iter_mut()
            .find(|row| row.family == family)
            .unwrap()
            .reach = Built(test);
    }
    let seeded = Inputs {
        rows: &rows,
        tests: &tests,
        ..inputs
    };
    refused(
        seeded,
        vec![
            "Drain: test `declared_off_probe` is under `cfg(any ())`, which the scanner cannot evaluate"
                .into(),
            "Suspend: test `ignored_probe` is ignored, and the hourly unit runs no ignored test".into(),
            "Resume: test `unbuilt_probe` is under `cfg(any ())`, which the scanner cannot evaluate"
                .into(),
        ],
    );

    // 7. Two arms that share a family name.
    model_families!(shared_family, shared_alphabet;
        Command::Drop(ticket) if *ticket > 1 => "Drop", Command::Drop(2););
    let (table, alphabet) = (tally(outcomes, shared_family), shared_alphabet());
    let seeded = Inputs {
        alphabet: &alphabet,
        family: shared_family,
        table: &table,
        ..inputs
    };
    refused(seeded, vec!["Drop: two arms of the match name it".into()]);

    // 8. A witness step the row does not name: the Counter sender's unchanged visibility.
    let unchanged = UNCHANGED;
    let rows = rows_with("Life HiddenKept", &|row| {
        let named = row.witnesses.iter().filter(|(why, _)| *why != unchanged);
        row.witnesses = Box::leak(named.copied().collect::<Vec<_>>().into_boxed_slice());
    });
    let expected = tally_of("Life HiddenKept")
        .witness
        .iter()
        .filter(|((why, _), _)| *why == unchanged);
    let expected: Vec<String> = expected
        .map(|((_, app), count)| {
            let app = Fixture::from_id(*app).unwrap();
            format!("Life HiddenKept: {count} {app:?} schedules end in a witness step, `{unchanged}`, not named on the row")
        })
        .collect();
    assert!(expected.iter().any(|line| line.contains(" Counter ")));
    refused(
        Inputs {
            rows: &rows,
            ..inputs
        },
        expected,
    );

    // 9. A reload the ended host takes as the witness, claimed as refused.
    let rows = rows_with("Reload", &|row| row.reach = Refused);
    let taken = tally_of("Reload").taken;
    assert!(taken > 0);
    let mut expected = vec![format!(
        "Reload: REFUSED, but the adapter took {taken} of its steps"
    )];
    for ((why, app), count) in &tally_of("Reload").witness {
        let app = Fixture::from_id(*app).unwrap();
        expected.push(format!(
            "Reload: {count} {app:?} schedules end in a witness step, `{why}`, not named on the row"
        ));
    }
    refused(
        Inputs {
            rows: &rows,
            ..inputs
        },
        expected,
    );

    // 6. An unrelated difference on a recorded failure's steps: the same
    // fixture, law and failing schedule, another verdict pair at its last step.
    let (law, app, failing) = tally_of("Deliver")
        .failed
        .iter()
        .find(|(law, app, _)| *app == F::Timer && law == "Cancellation")
        .unwrap();
    let mut records = inputs.findings.iter();
    let record = records
        .find(|row| row.name == "timer-drop-uses-owner-refusal")
        .unwrap();
    let pair = cell(inputs, *app, failing);
    assert!(
        record.records_failure(*app, law, failing, Some(pair)),
        "the cell matches the record"
    );
    let mut cells = inputs.cells.clone();
    cells.insert(cell_key(*app, failing), "Cancelled/Accepted".into());
    refused(
        Inputs {
            cells: &cells,
            ..inputs
        },
        vec![
            "Deliver: 1 Timer schedules fail Cancellation, and no finding named on the row matches"
                .into(),
        ],
    );

    // A family the adapter cannot drive, claimed as built.
    let rows = rows_with("RestoreFrom", &|row| row.reach = Built(SEARCH));
    let count = tally_of("RestoreFrom").contain;
    refused(
        Inputs {
            rows: &rows,
            ..inputs
        },
        vec![format!(
            "RestoreFrom: BUILT, but the adapter drove none of its {count} schedules"
        )],
    );

    // An open gap still needs a reason.
    let rows = rows_with("Life Active", &|row| {
        row.gaps = &[Gap {
            state: Open(""),
            ..SUSPENDED_VISIBILITY
        }];
    });
    refused(
        Inputs {
            rows: &rows,
            ..inputs
        },
        vec![format!(
            "Life Active: OPEN gap `{}` says nothing",
            SUSPENDED_VISIBILITY.lacks
        )],
    );

    // A contracted gap whose record is absent.
    let rows = rows_with("Deliver", &|row| {
        let mut gaps = row.gaps.to_vec();
        gaps[0].state = Contracted {
            records: &["unnumbered-stream-message"],
            test: "ordered_stream_messages_have_no_numbered_receiver",
        };
        row.gaps = Box::leak(gaps.into_boxed_slice());
    });
    refused(
        Inputs {
            rows: &rows,
            ..inputs
        },
        vec![
            "Deliver: CONTRACTED record `unnumbered-stream-message` is absent".into(),
            format!(
                "Deliver: {} Subscription schedules lack `the completion door has no numbered stream receiver`, CONTRACTED by [\"unnumbered-stream-message\"], which list []",
                tally_of("Deliver").lacks[&(
                    "the completion door has no numbered stream receiver".to_owned(),
                    F::Subscription as u16
                )]
            ),
        ],
    );
}
