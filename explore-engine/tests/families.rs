// The family table reads the search outcomes and the declared records only.
#[allow(dead_code)]
#[path = "support/findings.rs"]
mod records;
#[allow(dead_code)]
#[path = "search/support.rs"]
mod support;

use exact_explore_engine::Harness;
use exact_explore_runner::Prepared;
use exact_model::{
    Answer, Call, Command, Completion, Life, OwnerKind, SyncCall, fixtures::Fixture,
};
use records::Finding;
use std::collections::{BTreeMap, BTreeSet};
use std::{fs, path::Path, time::Instant};
use support::{Corpus, Outcome};
use syn::{Attribute, Item, Meta};

/// One arm per family: the pattern that classifies a command, the family's
/// name and one command of it. `family` and `alphabet` are both made from the
/// arms, so the alphabet names every family the match returns; the match is
/// exhaustive over the model's `Command` and the call, life and owner kind it
/// carries, so a new variant fails to compile until it has an arm.
macro_rules! families {
    ($family:ident, $alphabet:ident;
     $($pattern:pat $(if $guard:expr)? => $name:literal, $example:expr;)*) => {
        fn $family(command: &Command) -> &'static str {
            match command {
                $($pattern $(if $guard)? => $name,)*
            }
        }
        fn $alphabet() -> Vec<(&'static str, Command)> {
            vec![$(($name, $example)),*]
        }
    };
}

/// The model's families, after the arms given first.
macro_rules! model_families {
    ($family:ident, $alphabet:ident; $($first:tt)*) => {
        families! { $family, $alphabet; $($first)*
            Command::Call { call: Call::Posted, .. } => "Call Posted", call(Call::Posted);
            Command::Call { call: Call::Sync(SyncCall::Boot), .. } => "Call Sync Boot",
                call(Call::Sync(SyncCall::Boot));
            Command::Call { call: Call::Sync(SyncCall::PlanSwap), .. } => "Call Sync PlanSwap",
                call(Call::Sync(SyncCall::PlanSwap));
            Command::Call { call: Call::Sync(SyncCall::Resize), .. } => "Call Sync Resize",
                call(Call::Sync(SyncCall::Resize));
            Command::Call { call: Call::Sync(SyncCall::Agent), .. } => "Call Sync Agent",
                call(Call::Sync(SyncCall::Agent));
            Command::Call { call: Call::Sync(SyncCall::Press), .. } => "Call Sync Press",
                call(Call::Sync(SyncCall::Press));
            Command::Life { life: Life::Active, .. } => "Life Active", life(Life::Active);
            Command::Life { life: Life::HiddenKept, .. } => "Life HiddenKept",
                life(Life::HiddenKept);
            Command::Life { life: Life::HiddenPaused, .. } => "Life HiddenPaused",
                life(Life::HiddenPaused);
            Command::Life { life: Life::Inactive, .. } => "Life Inactive", life(Life::Inactive);
            Command::Life { life: Life::Retired, .. } => "Life Retired", life(Life::Retired);
            Command::Create { kind: OwnerKind::Session, .. } => "Create Session",
                create(OwnerKind::Session);
            Command::Create { kind: OwnerKind::Visit, .. } => "Create Visit",
                create(OwnerKind::Visit);
            Command::Create { kind: OwnerKind::Component, .. } => "Create Component",
                create(OwnerKind::Component);
            Command::Create { kind: OwnerKind::Argument, .. } => "Create Argument",
                create(OwnerKind::Argument);
            Command::Drain => "Drain", Command::Drain;
            Command::Deliver { .. } => "Deliver", Command::Deliver { ticket: 1, completion: reply() };
            Command::ForeignDelivery { .. } => "ForeignDelivery",
                Command::ForeignDelivery { session: 1, ticket: 1, completion: reply() };
            Command::Delay => "Delay", Command::Delay;
            Command::Drop(_) => "Drop", Command::Drop(1);
            Command::Retire(_) => "Retire", Command::Retire(0);
            Command::Suspend => "Suspend", Command::Suspend;
            Command::Resume => "Resume", Command::Resume;
            Command::Reload => "Reload", Command::Reload;
            Command::RefuseNext => "RefuseNext", Command::RefuseNext;
            Command::End => "End", Command::End;
            Command::Restore => "Restore", Command::Restore;
            Command::RestoreFrom(_) => "RestoreFrom",
                Command::RestoreFrom(Box::new(Fixture::Durable.model().into_durable()));
        }
    };
}

model_families!(family, alphabet;);

fn call(call: Call) -> Command {
    Command::Call {
        call,
        owner: 0,
        action: 0,
    }
}

fn life(life: Life) -> Command {
    Command::Life { owner: 0, life }
}

fn create(kind: OwnerKind) -> Command {
    Command::Create {
        parent: 0,
        kind,
        key: 0,
    }
}

fn reply() -> Completion {
    Completion {
        sequence: 0,
        answer: Answer::Value(1),
    }
}

/// Candidate schedules of the search corpus that contain a family, and what
/// the family's steps in them did.
#[derive(Default)]
struct Tally {
    contain: usize,
    matched: usize,
    differs: usize,
    refused: usize,
    /// Schedules whose last step is of the family and was driven at the boundary.
    driven: usize,
    /// Schedules whose last step is of the family and supplied only the witness.
    witness: BTreeMap<&'static str, usize>,
    /// Steps of the family the adapter took, at any position of a schedule.
    taken: usize,
    /// Law failures at a step of the family: law, fixture, schedule to the failing step.
    failed: Vec<(String, Fixture, Vec<Command>)>,
    /// Steps of the family the adapter could not take, by reason and fixture.
    lacks: BTreeMap<(String, u16), usize>,
    /// Matched schedules whose step of the family exempts them from the shared laws.
    unreplayed: BTreeMap<(String, u16), usize>,
}

type Table = BTreeMap<&'static str, Tally>;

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

fn tally(outcomes: &[(Fixture, Outcome)], family: fn(&Command) -> &'static str) -> Table {
    let mut table = Table::new();
    for (app, outcome) in outcomes {
        let (commands, taken) = match outcome {
            Outcome::Refused(commands, at, _) => (commands, &commands[..*at]),
            Outcome::Differs(commands, ..) | Outcome::Matched(commands, _) => {
                (commands, &commands[..])
            }
        };
        for name in commands.iter().map(family).collect::<BTreeSet<_>>() {
            let tally = table.entry(name).or_default();
            tally.contain += 1;
            match outcome {
                Outcome::Refused(..) => tally.refused += 1,
                Outcome::Differs(..) => tally.differs += 1,
                Outcome::Matched(..) => tally.matched += 1,
            }
        }
        for step in taken {
            table.get_mut(family(step)).unwrap().taken += 1;
        }
        match outcome {
            Outcome::Refused(_, index, reason) => {
                let lacks = &mut table.get_mut(family(&commands[*index])).unwrap().lacks;
                *lacks
                    .entry((reason.lacks.clone(), *app as u16))
                    .or_default() += 1;
            }
            Outcome::Differs(_, law, failing) => {
                let failure = (law.clone(), *app, failing.clone());
                let tally = table.get_mut(family(failing.last().unwrap())).unwrap();
                tally.failed.push(failure);
            }
            Outcome::Matched(_, edge) => {
                let tally = table.get_mut(family(commands.last().unwrap())).unwrap();
                match edge {
                    None => tally.driven += 1,
                    Some(why) => *tally.witness.entry(why).or_default() += 1,
                }
                let exempt = commands
                    .iter()
                    .filter(|step| records::skips_shared_laws(step));
                for name in exempt.map(family).collect::<BTreeSet<_>>() {
                    let key = (records::UNREPLAYED.to_owned(), *app as u16);
                    *table
                        .get_mut(name)
                        .unwrap()
                        .unreplayed
                        .entry(key)
                        .or_default() += 1;
                }
            }
        }
    }
    table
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
    /// Neither: `door` names an engine input that does not exist, or is None
    /// when the smallest move is an adapter change in `explore-engine/`.
    Open {
        smallest: &'static str,
        door: Option<&'static str>,
    },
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
    /// Records of `findings.toml` that account for the family's law failures.
    findings: &'static [&'static str],
}

use Fixture as F;
use Reach::{Built, Refused, Unreached, Witness};
use State::{Contracted, Open};

const SEARCH: &str = "ten_counterparts_at_runner_bounds";
const PRESSES: &str = "fixture_controls_take_the_representable_families";
const SHARED: &str = "the shared alphabet (exact-explore search) generates no such command";
const SCHEDULE: &str = "command supplies only the schedule witness";
const FIFO: &str = "the fixture's control is a posted input that runs after the presses queued before it; a host input outside the FIFO, or a contract pinning that order";
const HIDING: &str = "hiding the sender cannot retire or inactivate its root-owned work";
const HIDING_OPEN: State = Open {
    smallest: "a contract record for the fixture, pinned by a test that removes its sender and keeps its root replies live, as the records of the contracted fixtures are",
    door: None,
};
const QUEUED: &str = "fixture visibility cannot overtake queued presses";
const RELOAD: &str = "Engine has no code reload preserving state and advancing generation";
const FIFO_OPEN: State = Open {
    smallest: FIFO,
    door: None,
};

const ROWS: &[Row] = &[
    Row {
        family: "Call Posted",
        reach: Built(PRESSES),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Call Sync Press",
        reach: Built(PRESSES),
        gaps: &[Gap {
            lacks: records::UNREPLAYED,
            fixtures: &[],
            state: Open {
                smallest: "a law witness that settles a press at the barrier as the host does, so the shared laws replay press schedules; or a contract pinning each difference the replay finds",
                door: None,
            },
        }],
        findings: &[],
    },
    Row {
        family: "Call Sync Boot",
        reach: Unreached(SHARED),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Call Sync PlanSwap",
        reach: Unreached(SHARED),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Call Sync Resize",
        reach: Unreached(SHARED),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Call Sync Agent",
        reach: Unreached(SHARED),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Drain",
        reach: Built(PRESSES),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Deliver",
        reach: Built(PRESSES),
        gaps: &[
            Gap {
                lacks: "the completion door has no numbered stream receiver",
                fixtures: &[F::Subscription],
                state: Contracted {
                    records: &["ordered-stream-message"],
                    test: "ordered_stream_messages_have_no_numbered_receiver",
                },
            },
            Gap {
                lacks: "fixture timer payload configuration cannot overtake queued presses",
                fixtures: &[F::Timer],
                state: FIFO_OPEN,
            },
        ],
        findings: &[
            "timer-drop-uses-owner-refusal",
            "spent-timer-uses-owner-refusal",
            "inactive-timer-uses-owner-refusal",
        ],
    },
    Row {
        family: "ForeignDelivery",
        reach: Built(SEARCH),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Delay",
        reach: Witness(SCHEDULE),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Drop",
        reach: Built(PRESSES),
        gaps: &[Gap {
            lacks: "authored cancellation cannot overtake earlier queued presses",
            fixtures: &[],
            state: FIFO_OPEN,
        }],
        findings: &[],
    },
    Row {
        family: "Retire",
        reach: Built(SEARCH),
        gaps: &[
            Gap {
                lacks: HIDING,
                fixtures: &[F::RetiredReply, F::Overlap],
                state: Contracted {
                    records: &[
                        "retired-sender-leaves-root-call",
                        "retired-sender-leaves-second-root-call",
                    ],
                    test: "removing_a_sender_leaves_root_replies_live",
                },
            },
            Gap {
                lacks: HIDING,
                fixtures: UNCONTRACTED_RETIRE,
                state: HIDING_OPEN,
            },
            Gap {
                lacks: QUEUED,
                fixtures: &[],
                state: FIFO_OPEN,
            },
        ],
        findings: &[],
    },
    Row {
        family: "Life Active",
        reach: Built(SEARCH),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Life HiddenKept",
        reach: Built(SEARCH),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Life HiddenPaused",
        reach: Refused,
        gaps: &[Gap {
            lacks: "Engine has no entry to pause one owner",
            fixtures: &[],
            state: Open {
                smallest: "an engine input that pauses one owner's work while its view stays hidden",
                door: Some("owner pause (record owner-pause; its decision is outside this lane)"),
            },
        }],
        findings: &[],
    },
    Row {
        family: "Life Inactive",
        reach: Built(SEARCH),
        gaps: &[
            Gap {
                lacks: HIDING,
                fixtures: &[F::RetiredReply],
                state: Contracted {
                    records: &["inactive-sender-leaves-root-call"],
                    test: "removing_a_sender_leaves_root_replies_live",
                },
            },
            Gap {
                lacks: HIDING,
                fixtures: UNCONTRACTED_INACTIVE,
                state: HIDING_OPEN,
            },
            Gap {
                lacks: QUEUED,
                fixtures: &[],
                state: FIFO_OPEN,
            },
        ],
        findings: &[],
    },
    Row {
        family: "Life Retired",
        reach: Unreached(SHARED),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Create Session",
        reach: Unreached(SHARED),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Create Visit",
        reach: Witness(SCHEDULE),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Create Component",
        reach: Witness(SCHEDULE),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Create Argument",
        reach: Witness("fixture owner creation is a witness step"),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Suspend",
        reach: Built("session_suspension_schedule_and_control_agree"),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Resume",
        reach: Built("session_suspension_schedule_and_control_agree"),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Reload",
        reach: Refused,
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
                state: Open {
                    smallest: "a live code reload that keeps state, advances the generation and keeps pending durable work",
                    door: Some("code reload (record durable-work-reload declares the gap)"),
                },
            },
        ],
        findings: &[],
    },
    Row {
        family: "RefuseNext",
        reach: Witness(SCHEDULE),
        gaps: &[Gap {
            lacks: "a fixture refusal must be chosen before its press is posted",
            fixtures: &[],
            state: Open {
                smallest: "the fixture's refusal is chosen when its press is posted; a refusal input at commit, or a contract pinning that order",
                door: None,
            },
        }],
        findings: &[],
    },
    Row {
        family: "End",
        reach: Witness("host destruction has no engine entry"),
        gaps: &[],
        findings: &[],
    },
    Row {
        family: "Restore",
        reach: Built("durable_reload_and_checkpoint_import_pin_the_model_and_boundary"),
        gaps: &[],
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
            state: Open {
                smallest: "an engine input that imports a saved checkpoint and reconnects its pending operations",
                door: Some("checkpoint import (record durable-checkpoint-import declares the gap)"),
            },
        }],
        findings: &[],
    },
];

const UNCONTRACTED_RETIRE: &[Fixture] = &[
    F::MutationRefetch,
    F::Subscription,
    F::Durable,
    F::RefusedCommit,
    F::Unrecoverable,
    F::DurableOrdered,
];
const UNCONTRACTED_INACTIVE: &[Fixture] = &[
    F::MutationRefetch,
    F::Overlap,
    F::Subscription,
    F::Durable,
    F::RefusedCommit,
    F::Unrecoverable,
    F::DurableOrdered,
];

/// Test functions of this package, read from its sources: None for a test the
/// hourly unit runs, or why it does not.
type Tests = BTreeMap<String, Option<String>>;

fn tests() -> Tests {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut names = Tests::new();
    for dir in ["tests", "src"] {
        for entry in fs::read_dir(root.join(dir)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|ext| ext == "rs") {
                let file = syn::parse_file(&fs::read_to_string(&path).unwrap()).unwrap();
                collect(&file.attrs, &file.items, None, &mut names);
            }
        }
    }
    names
}

fn collect(attrs: &[Attribute], items: &[Item], outer: Option<String>, names: &mut Tests) {
    let outer = outer.or_else(|| unrun(attrs));
    for item in items {
        match item {
            Item::Fn(item) if item.attrs.iter().any(|a| a.path().is_ident("test")) => {
                let unrun = outer.clone().or_else(|| unrun(&item.attrs));
                let name = item.sig.ident.to_string();
                let entry = names.entry(name).or_insert_with(|| unrun.clone());
                if unrun.is_none() {
                    *entry = None;
                }
            }
            Item::Mod(item) => {
                let items = item.content.as_ref().map_or(&[][..], |content| &content.1);
                collect(&item.attrs, items, outer.clone(), names);
            }
            _ => {}
        }
    }
}

/// Why the hourly unit (`cargo test -p exact-explore-engine -- --nocapture`,
/// without `--include-ignored`) does not run an item with these attributes.
/// `cfg(test)` holds in a test build; the scanner evaluates no other `cfg`.
fn unrun(attrs: &[Attribute]) -> Option<String> {
    attrs.iter().find_map(|attr| match &attr.meta {
        meta if meta.path().is_ident("ignore") => {
            Some("is ignored, and the hourly unit runs no ignored test".into())
        }
        Meta::List(list) if list.path.is_ident("cfg") && list.tokens.to_string() == "test" => None,
        Meta::List(list) if list.path.is_ident("cfg") || list.path.is_ident("cfg_attr") => {
            let path = list.path.get_ident().unwrap();
            Some(format!(
                "is under `{path}({})`, which the scanner cannot evaluate",
                list.tokens
            ))
        }
        _ => None,
    })
}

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
}

fn refusals(inputs: Inputs) -> Vec<String> {
    let mut errors = vec![];
    let mut families = BTreeSet::new();
    for (name, command) in inputs.alphabet {
        let classified = (inputs.family)(command);
        if classified != *name {
            errors.push(format!("{name}: its alphabet command is of {classified}"));
        }
        families.insert(*name);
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
        Witness(reason) if !tally.witness.contains_key(reason) => {
            errors.push(format!("{name}: the adapter does not state `{reason}`"));
        }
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
    for gap in row.gaps {
        match gap.state {
            Contracted { records, test } => {
                named_tests.push(test);
                for record in records {
                    if !inputs.contracts.contains_key(*record) {
                        errors.push(format!("{name}: CONTRACTED record `{record}` is absent"));
                    }
                }
            }
            Open { smallest, door } if smallest.is_empty() || door == Some("") => {
                errors.push(format!("{name}: OPEN `{}` names no move", gap.lacks));
            }
            Open { .. } => {}
        }
    }
    for test in named_tests {
        match inputs.tests.get(test) {
            None => errors.push(format!("{name}: no test named `{test}`")),
            Some(Some(why)) => errors.push(format!("{name}: test `{test}` {why}")),
            Some(None) => {}
        }
    }
    for ((lacks, app), count) in tally.lacks.iter().chain(&tally.unreplayed) {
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
            [gap] => {
                if let Contracted { records, .. } = gap.state {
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
            }
            _ => errors.push(format!(
                "{name}: {app:?} `{lacks}` has {} states",
                covering.len()
            )),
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
            row.findings.contains(&finding.name.as_str()) && finding.matches(*app, law, failing)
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
            "{family}: contain {}, matched {}, differ {}, not driven {}; steps taken {}; last step driven {}, witness {:?}, failed {}; {:?}",
            t.contain,
            t.matched,
            t.differs,
            t.refused,
            t.taken,
            t.driven,
            t.witness,
            t.failed.len(),
            row.map(|row| row.reach)
        );
        for (heading, map) in [("cannot take", &t.lacks), ("unreplayed", &t.unreplayed)] {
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
        let mut failures = BTreeMap::<(&str, u16), (usize, BTreeSet<&str>)>::new();
        for (law, app, failing) in &t.failed {
            let entry = failures.entry((law, *app as u16)).or_default();
            entry.0 += 1;
            let matching = inputs
                .findings
                .iter()
                .filter(|f| f.matches(*app, law, failing));
            entry.1.extend(matching.map(|f| f.name.as_str()));
        }
        for ((law, app), (count, names)) in failures {
            let app = Fixture::from_id(app).unwrap();
            println!("  failed {count} {app:?} {law}: findings {names:?}");
        }
        for gap in row.map_or(&[][..], |row| row.gaps) {
            println!("  {:?} {:?}: {:?}", gap.lacks, gap.fixtures, gap.state);
        }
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
    let inputs = Inputs {
        alphabet: &alphabet,
        family,
        rows: ROWS,
        table: &table,
        tests: &tests,
        contracts: &contracts,
        findings: &findings,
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
    seeds(inputs, &outcomes);
    println!("checked in {:.3}s", started.elapsed().as_secs_f64());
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

    // 2. A contracted gap claimed for every fixture, while its records list two.
    let rows = rows_with("Retire", &|row| {
        let mut gaps = row.gaps.to_vec();
        gaps[0].fixtures = &[];
        gaps.remove(1);
        row.gaps = Box::leak(gaps.into_boxed_slice());
    });
    let mut expected = vec![];
    for ((lacks, app), count) in &tally_of("Retire").lacks {
        let app = Fixture::from_id(*app).unwrap();
        if lacks == HIDING && ![F::RetiredReply, F::Overlap].contains(&app) {
            expected.push(format!(
                "Retire: {count} {app:?} schedules lack `{HIDING}`, CONTRACTED by [\"retired-sender-leaves-root-call\", \"retired-sender-leaves-second-root-call\"], which list [RetiredReply, Overlap]"
            ));
        }
    }
    assert_eq!(expected.len(), UNCONTRACTED_RETIRE.len());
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
    let setup = F::Timer.setup();
    let reload = [setup.clone(), vec![Command::Reload]].concat();
    let then_drain = [reload.clone(), vec![Command::Drain]].concat();
    taken.push((F::Timer, Outcome::Matched(then_drain, None)));
    let law = "AcceptedEffects".to_owned();
    taken.push((F::Timer, Outcome::Differs(reload.clone(), law, reload)));
    let all: Vec<_> = outcomes.iter().cloned().chain(taken).collect();
    let table = tally(&all, family);
    let seeded = Inputs {
        table: &table,
        ..inputs
    };
    refused(
        seeded,
        vec![
            "Reload: REFUSED, but the adapter took 2 of its steps".into(),
            "Reload: 1 Timer schedules fail AcceptedEffects, and no finding named on the row matches"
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

    // 6. Named tests that the hourly unit does not run: ignored, and under a
    // `cfg` the scanner cannot evaluate.
    let source = "#[test] #[ignore] fn ignored_probe() {}\n\
        #[cfg(any())] mod off { #[test] fn unbuilt_probe() {} }";
    let file = syn::parse_file(source).unwrap();
    let mut tests = inputs.tests.clone();
    collect(&file.attrs, &file.items, None, &mut tests);
    let rows = rows_with("Suspend", &|row| row.reach = Built("ignored_probe"));
    let mut rows = rows;
    rows.iter_mut()
        .find(|row| row.family == "Resume")
        .unwrap()
        .reach = Built("unbuilt_probe");
    let seeded = Inputs {
        rows: &rows,
        tests: &tests,
        ..inputs
    };
    refused(
        seeded,
        vec![
            "Suspend: test `ignored_probe` is ignored, and the hourly unit runs no ignored test".into(),
            "Resume: test `unbuilt_probe` is under `cfg(any ())`, which the scanner cannot evaluate"
                .into(),
        ],
    );

    // A family the adapter cannot drive, claimed as built.
    let rows = rows_with("Reload", &|row| row.reach = Built(SEARCH));
    let count = tally_of("Reload").contain;
    refused(
        Inputs {
            rows: &rows,
            ..inputs
        },
        vec![format!(
            "Reload: BUILT, but the adapter drove none of its {count} schedules"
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
