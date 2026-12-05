//! Generated turn sequences on the list plans the core admits, against three oracles
//! (LLP 1190 C4, C5, C9.2). After each settled presentation the scene the host holds by
//! applying every published revision, and what the session retains, equal a fresh session's
//! brought to the same committed state from nothing (`state`). A turn the engine refuses
//! leaves the session's slots, reader, unpublished delta, kept index and last projection as
//! they were (`refusal`). Each turn's counted work, and each revision's, is within the cost
//! laws' bound for what it changed (`cost`). Every revision built from a delta is also
//! compared with the whole projection's comparison (`revision`). A failing sequence is
//! shrunk by deleting steps and rows while the same oracle still fails.
//!
//! `EXACT_FUZZ_SEQUENCES`, `EXACT_FUZZ_STEPS` and `EXACT_FUZZ_SEED` widen a run.
use super::*;
use crate::failure_tests::Host;
use crate::kept_tests::{first_difference, normal, seen, settle, shown_agrees};
use exact_core::table_work::TableCounters;
use std::collections::{BTreeMap, BTreeSet};

#[path = "fuzz_tests/actions.rs"]
mod actions;
#[path = "fuzz_tests/calls.rs"]
mod calls;
mod image;
use image::{differ, image};
#[path = "fuzz_tests/carried.rs"]
mod carried;
#[path = "fuzz_tests/checks.rs"]
mod checks;
#[path = "fuzz_tests/defects.rs"]
mod defects;
use defects::seed;
pub(crate) use defects::DEFECTS;
#[path = "fuzz_tests/notes.rs"]
mod notes;
#[path = "fuzz_tests/routes.rs"]
mod routes;
#[path = "fuzz_tests/styled.rs"]
mod styled;

/// splitmix64: a sequence is its seed.
pub(crate) struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: usize) -> usize {
        match n {
            0 => 0,
            n => (self.next() % n as u64) as usize,
        }
    }
    pub fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

pub(crate) type Row = (i64, String);

/// One generated step. A step that names something the engine no longer holds (a row that
/// is gone, a request that was never released) does nothing, so any subsequence replays.
#[derive(Clone, Debug)]
pub(crate) enum Step {
    /// Press the row with this id.
    Press(i64),
    /// Press the parent's relabel button.
    Relabel,
    /// Press refresh: a PATCH whose reply refreshes the list.
    Refresh,
    /// A list reply to the `pick`-th released list request, made by a named rule.
    List(usize, Vec<Row>, &'static str),
    /// The PATCH's reply to the `pick`-th released one.
    Patched(usize),
    /// A failed reply to the `pick`-th released request of either kind.
    Fail(usize),
    /// A reply delivered again to the `pick`-th spent capability.
    Again(usize, Vec<Row>),
    /// Open a location, as a host does.
    Open(String),
    /// The host's Back.
    Back,
    /// A location typed into the handler that writes the router.
    Follow(String),
    /// Take a revision and hold it unacknowledged.
    Take,
    /// Apply and acknowledge the held revision.
    Ack,
    /// Refuse the held revision as a presenter does.
    Refuse,
    /// Take, apply and acknowledge until nothing is pending, then run the state oracle.
    Settle,
}

impl Step {
    pub fn rule(&self) -> &'static str {
        match self {
            Step::Press(_) => "press",
            Step::Relabel => "relabel",
            Step::Refresh => "refresh",
            Step::List(.., rule) => rule,
            Step::Patched(_) => "patched",
            Step::Fail(_) => "fail",
            Step::Again(..) => "again",
            Step::Open(_) => "open",
            Step::Back => "back",
            Step::Follow(_) => "follow",
            Step::Take => "take",
            Step::Ack => "ack",
            Step::Refuse => "refuse",
            Step::Settle => "settle",
        }
    }
    fn turn(&self) -> bool {
        !matches!(self, Step::Take | Step::Ack | Step::Refuse | Step::Settle)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Variant {
    /// The E18 Rows plan.
    Rows,
    /// Routed, every row carrying a navigation key.
    Keyed,
    /// The rows' parent carries a label a button changes.
    Parent,
    /// A press changes the declared dimensions of a sibling of the list.
    Styled,
    /// The rows in a 96 px scroll container.
    Scroll,
    /// A row titled "trap" traps its key, refusing the turn.
    Trap,
    /// The rows sized to their content, so a title moves later rows' frames.
    Wide,
    /// The rows in groups by `id % 4`, each group's rows a keyed region nested in the
    /// group's occurrence.
    Nested,
    /// The rows in a column its insets size, beside an item of declared height: a list
    /// that overflows the column is refused at layout, after the turn's writes.
    Shrink,
    /// Each row's text and label computed through standard calls over its item and count.
    Calls,
    /// Keyed, under a route table its parent reads, with opens and Back.
    Routed,
    /// The rows and their parent carry properties no scene table presents, each bound to
    /// a cell a turn changes: a press changes a row's, a relabel the parent's and a reply
    /// the rows' titles.
    Carried,
}
pub(crate) const VARIANTS: [Variant; 12] = [
    Variant::Rows,
    Variant::Keyed,
    Variant::Parent,
    Variant::Styled,
    Variant::Scroll,
    Variant::Trap,
    Variant::Wide,
    Variant::Nested,
    Variant::Shrink,
    Variant::Calls,
    Variant::Routed,
    Variant::Carried,
];

fn replaced(src: &str, edits: &[(&str, &str)]) -> String {
    let mut src = src.to_string();
    for (from, to) in edits {
        assert_eq!(src.matches(from).count(), 1, "{from:?} is the anchor");
        src = src.replace(from, to);
    }
    src
}

pub(crate) fn source(v: Variant) -> String {
    let rows = include_str!("../../cost/src/rows.contract");
    let row_loop = "      for item in list key=item.id\n";
    match v {
        Variant::Rows => rows.into(),
        Variant::Calls => replaced(rows, &calls::EDITS),
        Variant::Routed => routes::source(&source(Variant::Keyed)),
        Variant::Keyed => replaced(
            rows,
            &[
                ("shape Row\n  id", "routes nav\n  home \"/\"\nshape Row\n  id"),
                (
                    "    button press=increment testId=`row-${item.id}`\n",
                    "    button press=increment navigationKey=`${item.id}` testId=`row-${item.id}`\n",
                ),
            ],
        ),
        Variant::Parent => replaced(
            rows,
            &[
                ("  action refresh\n", "  state title = \"rows\"\n  action relabel\n    title = `${title}!`\n  action refresh\n"),
                ("    column\n", "    column aria-label=title\n"),
                (
                    "      button press=refresh testId=\"refresh\"\n",
                    "      button press=relabel testId=\"relabel\"\n        text \"Relabel\"\n      button press=refresh testId=\"refresh\"\n",
                ),
            ],
        ),
        Variant::Styled => styled::source(rows),
        Variant::Scroll => replaced(
            rows,
            &[(
                "      for item in list key=item.id\n        Counter(item=item)\n",
                "      scroll height=96 testId=\"window\"\n        for item in list key=item.id\n          Counter(item=item)\n",
            )],
        ),
        Variant::Trap => replaced(
            rows,
            &[(
                row_loop,
                "      for item in list key=(item.title == \"trap\" ? item.id / 0 : item.id)\n",
            )],
        ),
        Variant::Wide => replaced(rows, &[("    column\n", "    column align-items=\"start\"\n")]),
        Variant::Shrink => replaced(
            rows,
            &[
                // One node with two fields bound to different cells: a turn can write one
                // and keep the other.
                (
                    "      text `${item.title} ${count}`\n",
                    "      text `${count}` aria-label=item.title\n",
                ),(
                "    column\n      for item in list key=item.id\n        Counter(item=item)\n      button press=refresh testId=\"refresh\"\n        text \"Refresh\"\n",
                "    main width=\"100%\" height=\"100%\"\n      column position=\"absolute\" inset=0\n        for item in list key=item.id\n          Counter(item=item)\n        view height=520 testId=\"tail\"\n          text \"tail\"\n        button press=refresh testId=\"refresh\"\n          text \"Refresh\"\n",
            )],
        ),
        Variant::Carried => replaced(
            rows,
            &[
                ("  action refresh\n", "  state title = \"rows\"\n  action relabel\n    title = `${title}!`\n  action refresh\n"),
                ("    column\n", "    column aria-label=title aria-controls=title aria-busy=(title == \"rows\")\n"),
                (
                    "      button press=refresh testId=\"refresh\"\n",
                    "      button press=relabel testId=\"relabel\"\n        text \"Relabel\"\n      button press=refresh testId=\"refresh\"\n",
                ),
                (
                    "    button press=increment testId=`row-${item.id}`\n      text `${item.title} ${count}`\n",
                    "    button press=increment aria-pressed=(count == 1) aria-selected=(count == 2) aria-keyshortcuts=item.title testId=`row-${item.id}`\n      text `${item.title} ${count}` aria-hidden=(count == 1)\n",
                ),
            ],
        ),
        Variant::Nested => replaced(
            rows,
            &[
                ("source rows() as shape Row[]", "shape Group\n  id: number\n  rows: Row[]\nsource rows() as shape Group[]"),
                ("  resource list = rows() as shape Row[]", "  resource list = rows() as shape Group[]"),
                (
                    "      for item in list key=item.id\n        Counter(item=item)\n",
                    "      for g in list key=g.id\n        view testId=`group-${g.id}`\n          for item in g.rows key=item.id\n            Counter(item=item)\n",
                ),
            ],
        ),
    }
}

pub(crate) fn body(rows: &[Row]) -> Vec<u8> {
    let items: Vec<String> = (rows.iter())
        .map(|(id, title)| format!("{{\"id\":{id},\"title\":\"{title}\"}}"))
        .collect();
    format!("[{}]", items.join(",")).into_bytes()
}

/// The reply body a variant's list source answers with: a nested plan's rows grouped by
/// `id % 4`, groups in the order their first row comes.
pub(crate) fn body_for(variant: Variant, rows: &[Row]) -> Vec<u8> {
    if variant != Variant::Nested {
        return body(rows);
    }
    let mut groups: Vec<(i64, Vec<Row>)> = vec![];
    for r in rows {
        let g = r.0.rem_euclid(4);
        match groups.iter_mut().find(|(id, _)| *id == g) {
            Some((_, rs)) => rs.push(r.clone()),
            None => groups.push((g, vec![r.clone()])),
        }
    }
    let items: Vec<String> = (groups.iter())
        .map(|(g, rs)| {
            format!(
                "{{\"id\":{g},\"rows\":{}}}",
                String::from_utf8(body(rs)).unwrap()
            )
        })
        .collect();
    format!("[{}]", items.join(",")).into_bytes()
}

/// A nested plan shows its rows by group.
fn grouped(variant: Variant, rows: &[Row]) -> Vec<Row> {
    if variant != Variant::Nested {
        return rows.to_vec();
    }
    let mut order: Vec<i64> = vec![];
    for r in rows {
        if !order.contains(&r.0.rem_euclid(4)) {
            order.push(r.0.rem_euclid(4));
        }
    }
    (order.iter())
        .flat_map(|g| {
            rows.iter()
                .filter(move |r| r.0.rem_euclid(4) == *g)
                .cloned()
        })
        .collect()
}

pub(crate) fn response(body: Vec<u8>) -> Reply {
    Reply::Response {
        status: 200,
        headers: vec![],
        body,
    }
}

/// What the host and the session hold: the committed state a fresh session is brought to.
#[derive(Clone, Debug, Default)]
struct Model {
    /// The list the region shows, `None` before the first reply.
    list: Option<Vec<Row>>,
    /// Each shown row's presses, by id.
    counts: BTreeMap<i64, u32>,
    labels: u32,
    /// The router a fresh session is brought to, made from `stack` when the state oracle
    /// runs.
    router: Option<exact_route::Router>,
    /// The visits the generated navigations leave, computed from the inputs alone.
    stack: routes::Stack,
}

impl Model {
    fn shown(&self) -> &[Row] {
        self.list.as_deref().unwrap_or(&[])
    }
    fn replace(&mut self, rows: Vec<Row>) {
        let ids: BTreeSet<i64> = rows.iter().map(|r| r.0).collect();
        self.counts.retain(|id, _| ids.contains(id));
        self.list = Some(rows);
    }
}

/// One oracle's refusal at one step.
#[derive(Clone, Debug)]
pub(crate) struct Failure {
    pub oracle: &'static str,
    pub step: usize,
    pub detail: String,
}

/// The work of one counted span.
fn minus(a: TableCounters, b: TableCounters) -> TableCounters {
    TableCounters {
        rows_rendered: a.rows_rendered - b.rows_rendered,
        rows_reconciled: a.rows_reconciled - b.rows_reconciled,
        bindings_run: a.bindings_run - b.bindings_run,
        keys_compared: a.keys_compared - b.keys_compared,
        rows_visited: a.rows_visited - b.rows_visited,
        sites_projected: a.sites_projected - b.sites_projected,
        pending_projected: a.pending_projected - b.pending_projected,
        entries_compared: a.entries_compared - b.entries_compared,
        commit_reclaims: a.commit_reclaims - b.commit_reclaims,
        acknowledgement_visits: a.acknowledgement_visits - b.acknowledgement_visits,
        bytes_copied: a.bytes_copied - b.bytes_copied,
        positions_shifted: a.positions_shifted - b.positions_shifted,
        positions_visited: a.positions_visited - b.positions_visited,
        whole_projections: a.whole_projections - b.whole_projections,
        orders_recomposed: a.orders_recomposed - b.orders_recomposed,
    }
}

/// The nodes a revision changes: its records, its side rows' nodes and its removed nodes.
pub(crate) fn changed(r: &Revision) -> u64 {
    changed_nodes(r).len() as u64
}
fn changed_nodes(r: &Revision) -> BTreeSet<u32> {
    let mut ids: BTreeSet<u32> = r.nodes.iter().map(|n| n.node).collect();
    struct Changed<'a>(&'a Revision, &'a mut BTreeSet<u32>);
    impl exact_scene::Visit for Changed<'_> {
        fn side<R: exact_scene::Side>(&mut self) {
            if R::BY_NODE {
                self.1
                    .extend(R::rows(self.0).iter().map(|r| r.key() as u32));
            }
        }
    }
    exact_scene::each_side(&mut Changed(r, &mut ids));
    let node = exact_scene::Table::Node as u32;
    let removed = r.removals.iter().filter(|x| x.table == node);
    ids.extend(removed.map(|x| x.key as u32));
    ids
}

/// How a list reply changes the shown list, by key: inserted, removed, moved (off one
/// longest increasing run of old positions) and changed titles.
fn edit_size(old: &[Row], new: &[Row]) -> (u64, u64, u64, u64) {
    let at: BTreeMap<i64, (usize, &String)> = (old.iter().enumerate())
        .map(|(i, (id, t))| (*id, (i, t)))
        .collect();
    let ids: BTreeSet<i64> = new.iter().map(|r| r.0).collect();
    let inserted = new.iter().filter(|r| !at.contains_key(&r.0)).count() as u64;
    let removed = old.iter().filter(|r| !ids.contains(&r.0)).count() as u64;
    let changed = (new.iter())
        .filter(|(id, t)| at.get(id).is_some_and(|(_, o)| *o != t))
        .count() as u64;
    let kept: Vec<usize> = new
        .iter()
        .filter_map(|r| at.get(&r.0).map(|a| a.0))
        .collect();
    // Longest strictly increasing subsequence by patience sorting.
    let mut tails: Vec<usize> = Vec::new();
    for &p in &kept {
        let i = tails.partition_point(|&t| t < p);
        match tails.get_mut(i) {
            Some(t) => *t = p,
            None => tails.push(p),
        }
    }
    let moved = (kept.len() - tails.len()) as u64;
    (inserted, removed, moved, changed)
}

/// How many of a nested plan's groups a reply changes: inserted, removed or with rows
/// that differ.
fn groups_touched(old: &[Row], new: &[Row]) -> u64 {
    let of = |rows: &[Row], g: i64| -> Vec<Row> {
        rows.iter()
            .filter(|r| r.0.rem_euclid(4) == g)
            .cloned()
            .collect()
    };
    (0..4).filter(|&g| of(old, g) != of(new, g)).count() as u64
}

/// Which oracles run, and the defect seeded in the live engine, if any.
#[derive(Clone, Debug)]
pub(crate) struct Config {
    pub oracles: BTreeSet<&'static str>,
    pub defect: Option<&'static str>,
}
pub(crate) const ORACLES: [&str; 6] = ["state", "refusal", "cost", "revision", "verdict", "panic"];
impl Default for Config {
    fn default() -> Self {
        let named = std::env::var("EXACT_FUZZ_ORACLES").ok();
        let oracles = (ORACLES.iter().copied())
            .filter(|o| {
                named
                    .as_deref()
                    .is_none_or(|n| n.split(',').any(|x| x == *o))
            })
            .collect();
        let defect = std::env::var("EXACT_FUZZ_DEFECT").ok();
        let defect = defect.and_then(|d| DEFECTS.iter().copied().find(|x| *x == d));
        Self { oracles, defect }
    }
}

/// What each oracle compared, so that a run that checks nothing is visible.
#[derive(Clone, Debug, Default)]
pub(crate) struct Stats {
    pub states: usize,
    /// Notes states also compared with a session built from their committed values.
    pub rebuilt: usize,
    /// Refused turns by verdict.
    pub refused: BTreeMap<String, usize>,
    pub revisions: usize,
    /// Revisions taken against an acknowledged base, whose work was bounded.
    pub costed: usize,
    pub structural: usize,
    pub turns: usize,
    /// Nested plans only: revisions against an acknowledged base built from the whole
    /// projection (two parents' runs at one place, C9.2), and the largest count of kept
    /// positions a revision shifted beyond twice its changed nodes.
    pub whole: usize,
    pub shifted_excess: u64,
}
impl Stats {
    pub fn add(&mut self, o: &Stats) {
        self.states += o.states;
        self.rebuilt += o.rebuilt;
        for (k, v) in &o.refused {
            *self.refused.entry(k.clone()).or_default() += v;
        }
        self.revisions += o.revisions;
        self.costed += o.costed;
        self.structural += o.structural;
        self.turns += o.turns;
        self.whole += o.whole;
        self.shifted_excess = self.shifted_excess.max(o.shifted_excess);
    }
}

/// A live engine driven by steps, with the model of its committed state.
struct Live<'p> {
    plan: &'p Plan,
    wide_start: Option<Plan>,
    variant: Variant,
    config: Config,
    host: Host,
    held: Option<Revision>,
    /// Released requests not yet answered: the work and whether it is the list's.
    work: Vec<(Work<Capability>, bool)>,
    spent: Vec<(Capability, bool)>,
    model: Model,
    /// Whether the presenter base is acknowledged, so a take must be built from the change.
    based: bool,
    failures: Vec<Failure>,
    step: usize,
    stats: Stats,
}

impl<'p> Live<'p> {
    fn new(plan: &'p Plan, variant: Variant, config: &Config) -> Self {
        Self::with_styles(
            plan,
            variant,
            config,
            exact_core_link::DYNAMIC.styles.unwrap(),
        )
    }

    fn with_styles(
        plan: &'p Plan,
        variant: Variant,
        config: &Config,
        styles: &'static exact_core_plan::StyleUnit,
    ) -> Self {
        let mut host = calls::host(plan, config.defect);
        host.engine.restyle(styles);
        host.engine.open("/").expect("the plan opens");
        if config.oracles.contains("revision") {
            host.engine.check = Some((0, vec![]));
        }
        if let Some(defect) = config.defect {
            seed(&mut host.engine, defect);
        }
        let wide_start = (variant == Variant::Styled).then(|| styled::wide_start(plan));
        let mut live = Self {
            plan,
            wide_start,
            variant,
            config: config.clone(),
            host,
            held: None,
            work: vec![],
            spent: vec![],
            model: Model::default(),
            based: false,
            failures: vec![],
            step: 0,
            stats: Stats::default(),
        };
        live.exec(&Step::Settle);
        live
    }

    fn fail(&mut self, oracle: &'static str, detail: String) {
        if !self.config.oracles.contains(oracle) {
            return;
        }
        self.failures.push(Failure {
            oracle,
            step: self.step,
            detail,
        });
    }

    fn table(&self) -> TableCounters {
        self.host.engine.table_work().unwrap_or_default()
    }

    fn released(&mut self) {
        for w in self.host.engine.take_work() {
            let list = w.method == "GET";
            self.work.push((w, list));
        }
        let _ = self.host.engine.take_cancelled();
    }

    fn node(&mut self, test_id: String) -> Option<u32> {
        match self.host.engine.sync(Question::Find { test_id }) {
            Ok(Answered::Node(node)) => node,
            _ => None,
        }
    }

    fn press(&mut self, test_id: String) -> Option<Verdict> {
        let node = self.node(test_id)?;
        let verdict = (
            self.host.engine.post(Event::Press { node }),
            self.host.engine.run(),
        );
        Some(verdict.1)
    }

    fn pick(&self, pick: usize, list: Option<bool>) -> Option<usize> {
        let matching: Vec<usize> = (0..self.work.len())
            .filter(|&i| list.is_none_or(|l| self.work[i].1 == l))
            .collect();
        matching.get(pick % matching.len().max(1)).copied()
    }

    fn deliver(&mut self, i: usize, reply: Reply) -> Verdict {
        let (w, list) = self.work.remove(i);
        let verdict = self.host.engine.deliver(&w.capability, reply);
        self.spent.push((w.capability, list));
        verdict
    }

    /// Run one step; a panic is a failure that ends the sequence.
    fn run(&mut self, step: &Step) -> bool {
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.exec(step)));
        if let Err(e) = ran {
            let text = crate::kept_tests::panic_text(&e);
            self.fail("panic", format!("{}: {text}", step.rule()));
            return false;
        }
        self.failures.is_empty()
    }

    /// Run one step and every oracle it reaches.
    fn exec(&mut self, step: &Step) {
        let before = self.table();
        // Finding a node numbers it for the host: a query before the turn, not the turn's.
        let target = match step {
            Step::Press(id) => Some(format!("row-{id}")),
            Step::Relabel => Some("relabel".into()),
            Step::Refresh => Some("refresh".into()),
            _ => None,
        };
        if let Some(t) = target {
            let _ = self.node(t);
        }
        let image_before = step.turn().then(|| image(&self.host));
        let shown = self.model.shown().to_vec();
        let mut list_reply: Option<Vec<Row>> = None;
        let verdict = match step {
            Step::Press(id) => {
                let v = self.press(format!("row-{id}"));
                if v == Some(Verdict::Accepted) {
                    *self.model.counts.entry(*id).or_default() += 1;
                }
                v
            }
            Step::Relabel => {
                let v = self.press("relabel".into());
                if v == Some(Verdict::Accepted) {
                    self.model.labels += 1;
                }
                v
            }
            Step::Refresh => self.press("refresh".into()),
            Step::Open(_) | Step::Back | Step::Follow(_) => {
                let expected = self.model.stack.step(step);
                let before = self.host.engine.turns.len();
                let v = routes::navigate(&mut self.host.engine, step);
                // Every input that opens a turn is one turn, as the current engine counts it.
                let opened = self.host.engine.turns.len() - before;
                let one = (opened != usize::from(expected.is_some()))
                    .then(|| format!("opened {opened} turns, the stack's {expected:?}"));
                let found = routes::differs(&self.host.engine, &self.model.stack, expected, v);
                for d in one.into_iter().chain(found) {
                    self.fail("state", format!("navigation {d}"));
                }
                v
            }
            Step::List(pick, rows, _) => match self.pick(*pick, Some(true)) {
                Some(i) => {
                    let v = self.deliver(i, response(body_for(self.variant, rows)));
                    if v == Verdict::Accepted {
                        let rows = grouped(self.variant, rows);
                        list_reply = Some(rows.clone());
                        self.model.replace(rows);
                    }
                    Some(v)
                }
                None => None,
            },
            Step::Patched(pick) => match self.pick(*pick, Some(false)) {
                Some(i) => Some(self.deliver(i, response(b"{\"id\":0,\"title\":\"p\"}".to_vec()))),
                None => None,
            },
            Step::Fail(pick) => match self.pick(*pick, None) {
                Some(i) => {
                    let list = self.work[i].1;
                    let failed = Reply::Failed {
                        kind: FailureKind::Network,
                        message: "offline".into(),
                    };
                    // A failed reply keeps the list's last value.
                    let v = self.deliver(i, failed);
                    let _ = list;
                    Some(v)
                }
                None => None,
            },
            Step::Again(pick, rows) => match self.spent.len() {
                0 => None,
                n => {
                    let (cap, _) = self.spent[pick % n].clone();
                    let v =
                        (self.host.engine).deliver(&cap, response(body_for(self.variant, rows)));
                    if v == Verdict::Accepted {
                        self.fail(
                            "verdict",
                            format!("a spent capability was accepted again: {cap:?}"),
                        );
                    }
                    Some(v)
                }
            },
            Step::Take => {
                self.take();
                None
            }
            Step::Ack => {
                self.ack();
                None
            }
            Step::Refuse => {
                if let Some(r) = self.held.take() {
                    let h = r.header;
                    let receipt = Acknowledgement::new(h.session, h.revision, h.generation);
                    let v = self.host.engine.refuse(receipt);
                    if v != Verdict::Accepted {
                        self.fail("verdict", format!("refusing the held revision: {v:?}"));
                    }
                    self.based = false;
                }
                None
            }
            Step::Settle => {
                self.ack();
                for _ in 0..64 {
                    if !self.take() {
                        break;
                    }
                    self.ack();
                }
                self.check_state();
                None
            }
        };
        self.released();
        if let Some(v) = verdict {
            self.stats.turns += 1;
            let after = self.table();
            self.cost_of_turn(step, v, minus(after, before), &shown, list_reply.as_deref());
            if v != Verdict::Accepted {
                *self.stats.refused.entry(format!("{v:?}")).or_default() += 1;
                let image_after = image(&self.host);
                if let Some(d) = differ(image_before.as_ref().unwrap(), &image_after) {
                    self.fail("refusal", format!("{v:?}: {d}"));
                }
            }
        }
        self.drain_check();
        self.step += 1;
    }

    fn drain_check(&mut self) {
        let Some((_, found)) = self.host.engine.check.as_mut() else {
            return;
        };
        let found: Vec<String> = found.drain(..).collect();
        for d in found {
            self.fail("revision", d);
        }
    }

    /// Take a revision, hold it, and bound the publication's work by what it changes.
    fn take(&mut self) -> bool {
        let before = self.table();
        let idle = idle(&self.host.engine, self.held.is_some());
        // The nodes the pending delta updates in place, by host number: one whose only
        // change is a carried column is projected and compared, and has no record.
        let e = &self.host.engine;
        let pending = e.session.as_ref().and_then(|s| s.core().pending_change());
        let updated: Vec<u32> = (pending.iter())
            .flat_map(|c| c.updated.iter().filter_map(|n| e.numbers.held(n.id)))
            .collect();
        let taken = self.host.engine.take_revision();
        let r = match taken {
            Ok(Some(r)) if idle => {
                let what = format!("revision {} while blocked or idle", r.header.revision);
                self.fail("revision", what);
                return false;
            }
            Ok(Some(r)) => r,
            Ok(None) => {
                let work = minus(self.table(), before);
                if idle && work != TableCounters::default() {
                    self.fail("cost", format!("an idle or blocked take works: {work:?}"));
                }
                return false;
            }
            Err(e) => {
                self.fail("revision", format!("take refused: {e}"));
                return false;
            }
        };
        let work = minus(self.table(), before);
        self.stats.revisions += 1;
        let structural = r
            .nodes
            .iter()
            .any(|n| self.host.scene.item(n.node).is_none())
            || r.removals
                .iter()
                .any(|x| x.table == exact_scene::Table::Node as u32);
        self.stats.structural += usize::from(structural && self.based);
        self.stats.costed += usize::from(self.based);
        if cfg!(debug_assertions) {
            let nodes = changed_nodes(&r);
            let carried = updated.iter().filter(|n| !nodes.contains(n)).count() as u64;
            let carried = if self.variant == Variant::Carried {
                carried
            } else {
                0
            };
            let c = nodes.len() as u64 + carried;
            let n = self.model.shown().len() as u64;
            let mut over = vec![];
            // A nested plan publishes two parents' runs at one place from the whole
            // projection, and its kept preorder moves every item after a splice that
            // changes length: both are counted, not bounded.
            let nested = self.variant == Variant::Nested;
            if nested && self.based {
                self.stats.whole += work.whole_projections as usize;
                let excess = work.positions_shifted.saturating_sub(2 * c + 2);
                self.stats.shifted_excess = self.stats.shifted_excess.max(excess);
            }
            let strict = std::env::var("EXACT_FUZZ_STRICT").is_ok();
            let whole = nested && work.whole_projections > 0 && !strict;
            if self.based && work.whole_projections > 0 && (!nested || strict) {
                over.push(format!("whole_projections {}", work.whole_projections));
            }
            if work.sites_projected > c + 2 && self.based && !whole {
                over.push(format!(
                    "sites_projected {} > {c} + 2",
                    work.sites_projected
                ));
            }
            if work.entries_compared > 14 * c + 32 && self.based && !whole {
                over.push(format!(
                    "entries_compared {} > 14 * {c} + 32",
                    work.entries_compared
                ));
            }
            if work.positions_shifted > 2 * c + 2 && !nested {
                over.push(format!(
                    "positions_shifted {} > 2 * {c} + 2",
                    work.positions_shifted
                ));
            }
            if work.bytes_copied > 8 * n + 64 + 8 * c && self.based {
                over.push(format!(
                    "bytes_copied {} > 8 * {n} + 64 + 8 * {c}",
                    work.bytes_copied
                ));
            }
            if !over.is_empty() {
                let what = format!(
                    "revision {} ({c} nodes changed): {}",
                    r.header.revision,
                    over.join(", ")
                );
                self.fail("cost", format!("{what}; {work:?}"));
            }
        }
        self.held = Some(r);
        true
    }

    fn ack(&mut self) {
        let Some(r) = self.held.take() else {
            return;
        };
        if let Err(e) = self.host.scene.apply(&r) {
            self.fail(
                "state",
                format!("the host refuses revision {}: {e}", r.header.revision),
            );
            return;
        }
        let before = self.table();
        let h = r.header;
        let v =
            self.host
                .engine
                .acknowledge(Acknowledgement::new(h.session, h.revision, h.generation));
        if v != Verdict::Accepted {
            self.fail("verdict", format!("acknowledging {}: {v:?}", h.revision));
        }
        let visits = minus(self.table(), before).acknowledgement_visits;
        if visits > 1 {
            self.fail("cost", format!("an acknowledgement visits {visits}"));
        }
        self.based = true;
        if let Some(d) = shown_agrees(&self.host) {
            self.fail("state", d);
        }
    }

    /// The turn's own work: what the region renders, reconciles and compares.
    fn cost_of_turn(
        &mut self,
        step: &Step,
        verdict: Verdict,
        work: TableCounters,
        shown: &[Row],
        reply: Option<&[Row]>,
    ) {
        if !cfg!(debug_assertions) {
            return;
        }
        // Matching a reply with kept rows reads each key twice (a reply's ingestion,
        // PerRow { 2, 16 }); a rendered row, inserted or changed, reads its own four times
        // (a key that reads the title is read again when the title changes).
        let (rendered, reconciled, keys) = match (step, reply) {
            (Step::Press(_), _) => (1, 1, 4),
            // A navigation renders and reconciles no row.
            (Step::Open(_) | Step::Back | Step::Follow(_), _) => (0, 0, 4),
            (Step::Relabel | Step::Refresh | Step::Patched(_), _) => (0, 0, 4),
            (_, Some(new)) if self.variant == Variant::Nested => {
                // Each group whose rows differ may render its node, and a nested region
                // reads each key six times over.
                let (i, r, m, c) = edit_size(shown, new);
                let g = groups_touched(shown, new);
                let n = (shown.len() + new.len()) as u64;
                (i + c + g, i + r + 2 * m + c + 2 * g, 6 * n + 4 * i + 32)
            }
            (_, Some(new)) => {
                let (i, r, m, c) = edit_size(shown, new);
                let n = (shown.len() + new.len()) as u64;
                (i + c, i + r + 2 * m + c, 2 * n + 4 * (i + c) + 16)
            }
            // A refused reply renders no more than an accepted one could.
            (Step::List(_, new, _) | Step::Again(_, new), None) => {
                let n = (shown.len() + new.len()) as u64;
                (n, n, 6 * n + 16)
            }
            _ => (0, shown.len() as u64, 4),
        };
        let mut over = vec![];
        if work.rows_rendered > rendered {
            over.push(format!("rows_rendered {} > {rendered}", work.rows_rendered));
        }
        if work.rows_reconciled > reconciled {
            over.push(format!(
                "rows_reconciled {} > {reconciled}",
                work.rows_reconciled
            ));
        }
        if work.keys_compared > keys {
            over.push(format!("keys_compared {} > {keys}", work.keys_compared));
        }
        if !over.is_empty() {
            self.fail(
                "cost",
                format!("{} {verdict:?}: {}", step.rule(), over.join(", ")),
            );
        }
    }

    /// The state oracle: the settled host scene and what the session retains equal a fresh
    /// session's brought to the model's state.
    fn check_state(&mut self) {
        self.stats.states += 1;
        self.model.router = (self.variant == Variant::Routed)
            .then(|| self.model.stack.router(self.plan))
            .flatten();
        // Boot the box at its final source value, without replaying any restyle.
        let plan = self
            .wide_start
            .as_ref()
            .filter(|_| self.model.labels % 2 == 1)
            .unwrap_or(self.plan);
        let mut cold = match cold(plan, self.variant, &self.model, self.config.defect) {
            Ok(c) => c,
            Err(e) => return self.fail("state", format!("the fresh session: {e}")),
        };
        let style_edge = (self.variant == Variant::Styled)
            .then(|| checks::style_difference(&self.host.engine, &cold.engine))
            .flatten();
        let scene = first_difference(&seen(&mut self.host), &seen(&mut cold));
        if let Some(edge) = style_edge {
            self.fail("state", format!("cold build differs at {edge}"));
        }
        if let Some(d) = scene {
            self.fail("state", format!("cold build {d}"));
        }
        if let Some(d) = kept_projection(&self.host.engine) {
            self.fail("state", format!("kept projection {d}"));
        }
        if let Some(d) = routes::kept(&self.host.engine) {
            self.fail("state", format!("route projection {d}"));
        }
    }
}

/// Whether a take has nothing to publish: a revision is held, or no change, route or
/// recovery is pending. Such a take does no publication work.
pub(crate) fn idle(e: &CoreEngine, held: bool) -> bool {
    let pending = e.session.as_ref().is_some_and(|s| s.core().has_revision());
    held || !(pending || e.publication.routed() || e.publication.recovering())
}

/// The publisher's kept projection against a whole projection of the same session: the
/// whole rows index (each row's place and origins, and no other row) and the keyed and
/// back-action indices.
fn kept_projection(e: &CoreEngine) -> Option<String> {
    let (session, last) = (e.session.as_ref()?, e.last.as_ref()?);
    let mut numbers = e.numbers.clone();
    let whole = e
        .sites
        .project::<true>(&session.style_reader(), &e.entries, &mut numbers);
    let whole = match whole {
        Ok(w) => w,
        Err(err) => return Some(format!("projection: {err}")),
    };
    if numbers != e.numbers {
        return Some("a whole projection numbers a node the kept numbers lack".into());
    }
    // The whole index, origins and surplus rows included.
    let (kept, rebuilt) = (last.rows.image(), whole.rows.image());
    if kept != rebuilt {
        let (a, b) = (kept.iter(), rebuilt.iter());
        let d = a.zip(b).find(|(a, b)| a != b);
        return Some(format!(
            "rows index: {} kept, {} rebuilt, first difference {d:?}",
            kept.len(),
            rebuilt.len()
        ));
    }
    let (a, b) = (&last.keyed, &whole.keyed);
    if (&a.backs, &a.nodes, &a.by_key) != (&b.backs, &b.nodes, &b.by_key) {
        return Some(format!(
            "keyed {:?} {:?}, whole {:?} {:?}",
            a.backs, a.nodes, b.backs, b.nodes
        ));
    }
    None
}

/// A fresh session brought to the model's state from nothing: opened, the shown list
/// delivered as its first reply, each row pressed as often as the model says, the label
/// changed as often, and only then settled, so that its one publication is a whole
/// projection and shares no step with the structural builder. A seeded defect is seeded in
/// it too, as a defect in the engine is in every session.
fn cold(
    plan: &Plan,
    variant: Variant,
    model: &Model,
    defect: Option<&'static str>,
) -> Result<Host, String> {
    let mut h = calls::host(plan, defect);
    h.engine.open("/").map_err(|e| format!("{e:?}"))?;
    if let Some(defect) = defect {
        seed(&mut h.engine, defect);
    }
    routes::restore(&mut h, model.router.as_ref())?;
    let work = h.engine.take_work();
    if let Some(rows) = &model.list {
        let get = work
            .iter()
            .find(|w| w.method == "GET")
            .ok_or("no list request")?;
        let v = h
            .engine
            .deliver(&get.capability, response(body_for(variant, rows)));
        if v != Verdict::Accepted {
            return Err(format!("the list reply: {v:?}"));
        }
    }
    for (id, n) in &model.counts {
        for _ in 0..*n {
            let found = h.engine.sync(Question::Find {
                test_id: format!("row-{id}"),
            });
            let Ok(Answered::Node(Some(node))) = found else {
                return Err(format!("row-{id} is not shown"));
            };
            h.engine.post(Event::Press { node });
            if h.engine.run() != Verdict::Accepted {
                return Err(format!("pressing row-{id}"));
            }
        }
    }
    for _ in 0..if variant == Variant::Styled {
        0
    } else {
        model.labels
    } {
        let found = h.engine.sync(Question::Find {
            test_id: "relabel".into(),
        });
        let Ok(Answered::Node(Some(node))) = found else {
            return Err("relabel is not shown".into());
        };
        h.engine.post(Event::Press { node });
        h.engine.run();
    }
    if h.engine.scene.based() {
        return Err("it was presented before its first publication".into());
    }
    settle(&mut h)?;
    Ok(h)
}

/// Generation: a list edit by a named rule, applied to `basis`.
fn edit(rng: &mut Rng, basis: &[Row], ids: &mut i64, trap: bool) -> (Vec<Row>, &'static str) {
    const WORDS: [&str; 8] = ["a", "bb", "note", "row", "long title", "x y z", "q", "kept"];
    let title = |rng: &mut Rng| {
        let w = WORDS[rng.below(WORDS.len())];
        let n = rng.below(1000);
        match rng.chance(5) {
            true => format!(
                "{w} {} {n}",
                "wraps across the row ".repeat(1 + rng.below(3))
            ),
            false => format!("{w} {n}"),
        }
    };
    let mut fresh = |rng: &mut Rng| {
        *ids += 1;
        (*ids, title(rng))
    };
    let mut rows = basis.to_vec();
    let n = rows.len();
    let pick = match trap && rng.chance(25) {
        true => 18,
        false => rng.below(19),
    };
    let rule = match pick {
        0 | 1 => {
            let at = rng.below(n + 1);
            rows.insert(at, fresh(rng));
            "insert-one"
        }
        2 => {
            for _ in 0..2 + rng.below(6) {
                let at = rng.below(rows.len() + 1);
                rows.insert(at, fresh(rng));
            }
            "insert-many"
        }
        3 | 4 if n > 0 => {
            rows.remove(rng.below(n));
            "remove-one"
        }
        5 if n > 0 => {
            for _ in 0..1 + rng.below(n) {
                if !rows.is_empty() {
                    rows.remove(rng.below(rows.len()));
                }
            }
            "remove-many"
        }
        6 => {
            rows.clear();
            "remove-all"
        }
        7 | 8 if n > 1 => {
            let r = rows.remove(rng.below(n));
            rows.insert(rng.below(n), r);
            "move-one"
        }
        9 if n > 2 => {
            for _ in 0..2 + rng.below(4) {
                let r = rows.remove(rng.below(n));
                rows.insert(rng.below(n), r);
            }
            "move-many"
        }
        10 if n > 1 => {
            rows.reverse();
            "reverse"
        }
        11 if n > 1 => {
            for i in (1..n).rev() {
                rows.swap(i, rng.below(i + 1));
            }
            "shuffle"
        }
        12 | 13 if n > 0 => {
            let i = rng.below(n);
            rows[i].1 = title(rng);
            "change-one"
        }
        14 if n > 0 => {
            for _ in 0..1 + rng.below(n) {
                let i = rng.below(n);
                rows[i].1 = title(rng);
            }
            "change-many"
        }
        15 => {
            for r in rows.iter_mut() {
                r.1 = title(rng);
            }
            "change-all"
        }
        16 => "none",
        17 => {
            // Insert, remove, move and change in one reply.
            if n > 0 {
                rows.remove(rng.below(n));
            }
            let at = rng.below(rows.len() + 1);
            rows.insert(at, fresh(rng));
            if rows.len() > 1 {
                let r = rows.remove(0);
                let at = rng.below(rows.len() + 1);
                rows.insert(at, r);
            }
            let i = rng.below(rows.len());
            rows[i].1 = title(rng);
            "mixed"
        }
        18 if trap => {
            // A real edit, then a row whose key traps: the turn is refused part-way.
            for i in 0..n {
                if rng.chance(30) {
                    rows[i].1 = title(rng);
                }
            }
            if n > 1 {
                rows.swap(0, n - 1);
            }
            let at = rng.below(n + 1);
            rows.insert(at, (fresh(rng).0, "trap".into()));
            "trap-key"
        }
        _ => {
            // `EXACT_FUZZ_BIG` makes a fresh list one of 200 to 2,000 rows.
            let big = std::env::var("EXACT_FUZZ_BIG").is_ok();
            let k = match (big, rng.chance(30)) {
                (true, _) => 200 + rng.below(1800),
                (false, true) => 20 + rng.below(60),
                (false, false) => rng.below(12),
            };
            rows = (0..k).map(|_| fresh(rng)).collect();
            "fresh"
        }
    };
    (rows, rule)
}

/// The next step, chosen against what the live engine holds.
fn propose(rng: &mut Rng, live: &Live<'_>, basis: &mut Vec<Row>, ids: &mut i64) -> Step {
    let shown = live.model.shown();
    loop {
        let step = match rng.below(100) {
            0..=9 if live.variant == Variant::Routed => routes::step(rng),
            0..=19 if !shown.is_empty() => Step::Press(shown[rng.below(shown.len())].0),
            20..=21 => Step::Press(*ids + 1),
            22..=26 => Step::Refresh,
            27..=28
                if matches!(
                    live.variant,
                    Variant::Parent | Variant::Styled | Variant::Carried
                ) =>
            {
                Step::Relabel
            }
            // A list reply needs a released list request: refresh, then answer the PATCH.
            29..=50 if !live.work.iter().any(|w| w.1) => match live.work.iter().any(|w| !w.1) {
                true => Step::Patched(rng.below(3)),
                false => Step::Refresh,
            },
            29..=50 => {
                // Edit the last reply generated, or what is shown, so replies race.
                let from = match rng.chance(70) {
                    true => shown.to_vec(),
                    false => basis.clone(),
                };
                let (rows, rule) = edit(rng, &from, ids, live.variant == Variant::Trap);
                *basis = rows.clone();
                Step::List(rng.below(4), rows, rule)
            }
            51..=56 => Step::Patched(rng.below(3)),
            57..=59 => Step::Fail(rng.below(4)),
            60..=62 => {
                let (rows, _) = edit(rng, shown, ids, false);
                Step::Again(rng.below(8), rows)
            }
            63..=74 => Step::Take,
            75..=84 => Step::Ack,
            85..=86 => Step::Refuse,
            87..=99 => Step::Settle,
            _ => continue,
        };
        return step;
    }
}

/// One generated sequence: its steps as run, and what failed.
pub(crate) fn generate(
    variant: Variant,
    seed: u64,
    len: usize,
    config: &Config,
) -> (Vec<Step>, Vec<Failure>, Stats) {
    let src = source(variant);
    let plan = contract::compile(&src).unwrap();
    let mut rng = Rng(seed);
    let mut live = Live::new(&plan, variant, config);
    let mut steps = vec![];
    let mut basis = vec![];
    let mut ids = 0;
    while steps.len() < len {
        let step = propose(&mut rng, &live, &mut basis, &mut ids);
        let ok = live.run(&step);
        steps.push(step);
        if !ok {
            break;
        }
    }
    if live.failures.is_empty() {
        live.run(&Step::Settle);
        steps.push(Step::Settle);
    }
    (steps, live.failures, live.stats)
}

/// Replay a sequence, stopping at its first failure.
pub(crate) fn replay(
    variant: Variant,
    plan: &Plan,
    steps: &[Step],
    config: &Config,
) -> Vec<Failure> {
    let mut live = Live::new(plan, variant, config);
    for s in steps {
        if !live.run(s) {
            return live.failures;
        }
    }
    live.run(&Step::Settle);
    live.failures
}

/// What two failures share when they are the same failure: the detail before its first
/// semicolon, without numbers.
pub(crate) fn signature(detail: &str) -> String {
    let head = detail.split(';').next().unwrap_or("");
    let head: String = head.chars().filter(|c| !c.is_ascii_digit()).collect();
    head.chars().take(120).collect()
}

/// The smallest subsequence on which `still` holds, by deleting chunks of halving size.
pub(crate) fn ddmin<T: Clone>(steps: Vec<T>, still: &dyn Fn(&[T]) -> bool) -> Vec<T> {
    let mut steps = steps;
    let mut chunk = steps.len() / 2;
    while chunk >= 1 {
        let mut i = 0;
        let mut removed = false;
        while i < steps.len() {
            let mut trial = steps.clone();
            let end = (i + chunk).min(trial.len());
            trial.drain(i..end);
            if still(&trial) {
                steps = trial;
                removed = true;
            } else {
                i += chunk;
            }
        }
        if !removed {
            chunk /= 2;
        }
    }
    steps
}

/// The smallest subsequence, with the fewest rows, on which `oracle` still fails.
pub(crate) fn shrink(
    steps: Vec<Step>,
    oracle: &str,
    want: &str,
    fails: &dyn Fn(&[Step]) -> Vec<Failure>,
) -> Vec<Step> {
    let still = |s: &[Step]| {
        fails(s)
            .iter()
            .any(|f| f.oracle == oracle && signature(&f.detail) == want)
    };
    let mut steps = ddmin(steps, &still);
    // Then the rows of each reply.
    for i in 0..steps.len() {
        let mut j = 0;
        loop {
            let Step::List(pick, rows, rule) = &steps[i] else {
                break;
            };
            if j >= rows.len() {
                break;
            }
            let mut fewer = rows.clone();
            fewer.remove(j);
            let mut trial = steps.clone();
            trial[i] = Step::List(*pick, fewer, rule);
            if still(&trial) {
                steps = trial;
            } else {
                j += 1;
            }
        }
    }
    steps
}

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Run `sequences` generated sequences of `len` steps on each variant; each failure
/// shrunk to a minimal sequence and reported with the oracle and rule that found it.
pub(crate) fn campaign(
    variants: &[Variant],
    sequences: u64,
    len: usize,
    base: u64,
    config: &Config,
    shrinking: bool,
) -> (Vec<String>, Stats, u64) {
    let mut report = vec![];
    let (mut runs, mut stats) = (0, Stats::default());
    for &variant in variants {
        let plan = contract::compile(&source(variant)).unwrap();
        for k in 0..sequences {
            let seed = base.wrapping_mul(1_000_003).wrapping_add(k);
            let (steps, failures, s) = generate(variant, seed, len, config);
            runs += 1;
            stats.add(&s);
            let Some(first) = failures.first() else {
                continue;
            };
            let at = first.step.min(steps.len() - 1);
            let mut line = format!(
                "{variant:?} seed {seed} step {} oracle {} rule {}\n  {}",
                first.step,
                first.oracle,
                steps[at].rule(),
                first.detail,
            );
            if shrinking {
                let cut = steps[..=at].to_vec();
                let fails = |s: &[Step]| replay(variant, &plan, s, config);
                let want = signature(&first.detail);
                let minimal = shrink(cut, first.oracle, &want, &fails);
                let again = replay(variant, &plan, &minimal, config);
                let same = again.iter().find(|f| signature(&f.detail) == want);
                let detail = same.map(|f| f.detail.clone()).unwrap_or_default();
                line += &format!("\n  minimal {minimal:?}\n  then {detail}");
            }
            report.push(line);
        }
    }
    (report, stats, runs)
}

/// The generated sequences on every list plan variant.
#[test]
fn generated_turns_agree_with_a_fresh_session() {
    let sequences = env("EXACT_FUZZ_SEQUENCES", 6);
    let len = env("EXACT_FUZZ_STEPS", 200) as usize;
    let base = env("EXACT_FUZZ_SEED", 1);
    let config = Config::default();
    let shrinking = env("EXACT_FUZZ_SHRINK", 1) == 1;
    let named = std::env::var("EXACT_FUZZ_VARIANTS").ok();
    let variants: Vec<Variant> = (VARIANTS.iter().copied())
        .filter(|v| {
            named
                .as_deref()
                .is_none_or(|n| n.split(',').any(|x| x == format!("{v:?}")))
        })
        .collect();
    if named
        .as_deref()
        .is_none_or(|v| v.split(',').any(|name| name == "Actions"))
    {
        actions::campaign(base, sequences, len);
    }
    let (report, stats, runs) = campaign(&variants, sequences, len, base, &config, shrinking);
    println!("FUZZ sequences {runs} {stats:?} failures {}", report.len());
    for line in &report {
        println!("FUZZ {line}");
    }
    assert!(report.is_empty(), "{}", report.join("\n"));
}
