//! Generated turns, accepted and refused, through each cause of a staged commit: a seek, a
//! reorder turn whose batch reaches the grip, and a settled turn while a list edge is held.
//! Every input has the verdict its kind gives, a refusal counts as one after a write only
//! when the first phase handed the kernel ops and the cause's later phase was entered, and
//! after each refusal the session shows what a fresh session shows after the accepted
//! turns alone (LLP 1196 D1b item 5).
use super::*;
use crate::instance::collection::{CollectionFeedback, RowMeasurement};
use crate::instance::RefusalFault;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

thread_local! {
    /// The seed, for the test's own thread: a refused staged commit keeps its tree.
    static KEPT: Cell<bool> = const { Cell::new(false) };
}

impl<D: DataSource> Runner<D> {
    /// The seed's branch of [`Runner::abort_staged`]: close the staged commit as written.
    pub(super) fn keeps_refused_tree(&mut self) -> bool {
        KEPT.get() && self.kernel.finish_document_commit().is_ok()
    }
}

struct Rows;
impl DataSource for Rows {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }
}

/// One counter, one trap and one list. `edit` writes the counter, which a row beside the
/// list follows, so its batch sets the children of a held grip's ancestor; `seek` writes
/// the counter and then seeks; `trap` writes the counter and a divisor the view cannot be
/// built with.
const SOURCE: &str = r#"component App
  state count = 0
  state divisor = 1
  state last = ""
  action edit
    count = count + 1
  action seek
    count = count + 2
    scrollIntoView("feed", "r80")
  action trap
    count = count + 100
    divisor = 0
  action dropped(item: string, before: option<string>)
    last = item
  view
    column
      text `${count}` testId="count"
      for probe in range(1 / divisor) key=probe
        text "probe"
      for odd in range(count % 2) key=odd
        text "odd"
      list id="feed" testId="feed" virtualized=true height=60 estimated-item-height=20 reorderdrop=dropped
        for j in range(100) key=`r${j}`
          column reorderFor="feed" testId=`grip-${j}` height=20
            text `${j}`
"#;

/// A cause of a staged commit: how a session comes to stage, the action whose commit is
/// staged, and the checkpoint its later phase passes after the first phase has written.
#[derive(Clone, Copy)]
struct Cause {
    name: &'static str,
    action: &'static str,
    later: &'static str,
    prepare: fn(&mut Runner<Rows>),
    before_turn: fn(&mut Runner<Rows>),
}

const CAUSES: [Cause; 3] = [
    Cause {
        name: "seek",
        action: "seek",
        later: "into_view",
        prepare: measure,
        before_turn: |_| {},
    },
    Cause {
        name: "reorder",
        action: "edit",
        later: "reconcile_reorder",
        prepare: hold_grip,
        before_turn: |_| {},
    },
    Cause {
        name: "held edge",
        action: "edit",
        later: "held_edge",
        prepare: measure,
        before_turn: hold_edge,
    },
];

fn measure(r: &mut Runner<Rows>) {
    measure_with(r, None);
}

fn measure_with(r: &mut Runner<Rows>, interaction: Option<ViewId>) {
    for list in r.collections() {
        let measurements = list
            .rows
            .iter()
            .map(|row| RowMeasurement {
                view: row.view,
                epoch: row.epoch,
                size: 20.0,
            })
            .collect();
        let answer = r
            .collection_feedback(CollectionFeedback {
                view: list.view,
                revision: list.revision,
                scroll_sequence: list.scroll_sequence + 1,
                offset: 0.0,
                port_main: 60.0,
                port_cross: 320.0,
                cross: 320.0,
                padding: [0.0; 2],
                measurements,
                focus_view: None,
                interaction_view: interaction,
            })
            .unwrap();
        assert!(answer.error.is_none(), "{:?}", answer.error);
    }
}

/// A reorder begun on the first row's grip and left held.
fn hold_grip(r: &mut Runner<Rows>) {
    let grip = r.kernel.find_first_by_test_id("grip-0").unwrap();
    let view = r.kernel.node_by_key(grip).unwrap().id;
    for pass in 0..3 {
        measure_with(r, (pass == 2).then_some(view));
    }
    let binding = r.reorder_binding(grip).expect("the grip binds its list");
    let geometry = r.reorder_geometry(binding.list).expect("measured");
    assert!(r.begin_reorder(binding, geometry).unwrap().is_some());
}

/// The list's edge waits, as under a covered route, for the next settled turn.
fn hold_edge(r: &mut Runner<Rows>) {
    let list = r.collections()[0].view;
    if !r.held_edges.contains(&list) {
        r.held_edges.push(list);
    }
}

fn boot(cause: Cause) -> Runner<Rows> {
    let plan = contract::compile(SOURCE).unwrap();
    let kernel = exact_kernel::Kernel::with_monospace();
    let mut r = Runner::boot(plan, Rows, kernel, Default::default(), "/").unwrap();
    (cause.prepare)(&mut r);
    r
}

/// What a session shows: its tree by type, test id and text, and its slots.
fn shown(r: &Runner<Rows>) -> String {
    fn walk(r: &Runner<Rows>, view: ViewId, depth: usize, out: &mut String) {
        use exact_kernel::PropId::{TestId, Text};
        let node = r.kernel.node(view).unwrap();
        let (id, text) = (node.props.str(TestId), node.props.str(Text));
        out.push_str(&format!("{depth} {:?} {id:?} {text:?}\n", node.node_type));
        for child in node.children() {
            walk(r, child, depth + 1, out);
        }
    }
    let mut out = format!("{:?}\n", r.slots);
    for root in r.kernel.roots() {
        walk(r, root, 0, &mut out);
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Turn {
    /// The cause's action: a staged commit, accepted.
    Staged,
    /// The cause's action, refused at its later phase: after the first write.
    Late,
    /// A trap in the turn's own update: refused before any write.
    Early,
}

/// What the kernel was handed and whether the later phase was entered, read from the
/// recording fault a turn ran under.
struct Seen {
    result: Result<(), String>,
    handed: usize,
    later: usize,
}

fn turn(r: &mut Runner<Rows>, cause: Cause, turn: Turn) -> Seen {
    (cause.before_turn)(r);
    let fault = Rc::new(RefCell::new(RefusalFault {
        point: cause.later,
        // A fault that is never reached its skip only counts the passes.
        skip: if turn == Turn::Late { 0 } else { usize::MAX },
        hits: 0,
        operations: Vec::new(),
    }));
    r.refusal_fault = Some(fault.clone());
    let action = if turn == Turn::Early {
        "trap"
    } else {
        cause.action
    };
    let result = r
        .act(action, vec![])
        .map(|_| ())
        .map_err(|e| format!("{e:?}"));
    r.refusal_fault = None;
    let fault = fault.borrow();
    Seen {
        result,
        handed: fault.operations.len(),
        later: fault.hits,
    }
}

/// Whether `session` shows what a session opened afresh shows after `accepted` turns.
fn as_from_scratch(cause: Cause, session: &Runner<Rows>, accepted: usize) -> Result<(), String> {
    let mut fresh = boot(cause);
    for _ in 0..accepted {
        turn(&mut fresh, cause, Turn::Staged).result.unwrap();
    }
    let (session, fresh) = (shown(session), shown(&fresh));
    if session == fresh {
        Ok(())
    } else {
        Err(format!(
            "the session differs from {accepted} accepted turns alone:\n{session}\n{fresh}"
        ))
    }
}

/// One cause's generated sequences: the refusals after a write it covered, or the first
/// input whose verdict, phase or replay is not its kind's.
fn generated(cause: Cause) -> Result<usize, String> {
    let mut after_a_write = 0;
    for seed in 1..=4u64 {
        let mut random = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut session = boot(cause);
        let mut accepted = 0;
        for step in 0..24 {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            let kind = [Turn::Staged, Turn::Late, Turn::Early, Turn::Late][(random % 4) as usize];
            let seen = turn(&mut session, cause, kind);
            let at = format!("{}, seed {seed}, step {step}, {kind:?}", cause.name);
            match (kind, &seen.result) {
                (Turn::Staged, Ok(())) => {
                    if seen.later == 0 {
                        return Err(format!("{at}: accepted without its later phase"));
                    }
                    accepted += 1;
                    continue;
                }
                (Turn::Late, Err(_)) => {
                    if seen.handed == 0 || seen.later != 1 {
                        return Err(format!(
                            "{at}: refused with {} ops handed over and {} entries of the later phase",
                            seen.handed, seen.later
                        ));
                    }
                    after_a_write += 1;
                }
                (Turn::Early, Err(_)) => {
                    if seen.later != 0 {
                        return Err(format!("{at}: a trap entered the later phase"));
                    }
                }
                (_, result) => return Err(format!("{at}: {result:?}")),
            }
            as_from_scratch(cause, &session, accepted).map_err(|e| format!("{at}: {e}"))?;
            if as_from_scratch(cause, &session, accepted + 1).is_ok() {
                return Err(format!("{at}: one more accepted turn shows the same"));
            }
        }
        as_from_scratch(cause, &session, accepted)?;
    }
    Ok(after_a_write)
}

#[test]
fn a_generated_sequence_is_a_fresh_session_after_each_refusal_through_each_cause() {
    for cause in CAUSES {
        let after_a_write = generated(cause).unwrap();
        eprintln!("{}: {after_a_write} refusals after a write", cause.name);
        assert!(after_a_write >= 20, "{}: {after_a_write}", cause.name);
    }
}

/// The seed: the tree is not put back after a refused staged commit. Each cause refuses it.
#[test]
fn the_generated_sequence_refuses_a_tree_that_is_not_put_back_through_each_cause() {
    KEPT.set(true);
    for cause in CAUSES {
        let refused = generated(cause).unwrap_err();
        eprintln!(
            "{} refuses the seed: {}",
            cause.name,
            refused.lines().next().unwrap()
        );
        assert!(refused.contains("the session differs"), "{refused}");
    }
    KEPT.set(false);
}
