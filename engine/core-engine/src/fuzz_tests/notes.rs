//! Generated turns on the real Notes plan: presses to a note, typing, saving, Back and
//! routed opens, with list, detail and save replies answered, failed, repeated and late,
//! and revisions held, acknowledged late and refused. A Notes visit is numbered by the
//! router's history, so the fresh session the state oracle compares with is brought to the
//! live session's committed state by its committed turns alone, in order, with no
//! publication until the end: every turn the live session accepted or refused at commit,
//! each with the verdict the live session gave it.
use super::*;

/// One generated Notes step. A step naming something the engine no longer holds does
/// nothing, so any subsequence replays.
#[derive(Clone, Debug)]
pub(crate) enum NotesStep {
    /// Press a node by test id: a row, Save, or Home.
    Press(String),
    /// Type into the title field.
    Type(String),
    Back,
    Open(String),
    /// A reply to the `pick`-th released request whose path ends in `suffix`.
    Reply(usize, &'static str, Vec<u8>, &'static str),
    Fail(usize),
    Again(usize),
    Take,
    Ack,
    Refuse,
    Settle,
}

impl NotesStep {
    fn rule(&self) -> &'static str {
        match self {
            NotesStep::Press(id) if id.starts_with("row-") => "open-note",
            NotesStep::Press(id) if id == "save" => "save",
            NotesStep::Press(_) => "home",
            NotesStep::Type(t) if t.len() > 1 << 20 => "type-huge",
            NotesStep::Type(_) => "type",
            NotesStep::Back => "back",
            NotesStep::Open(_) => "open-url",
            NotesStep::Reply(.., rule) => rule,
            NotesStep::Fail(_) => "fail",
            NotesStep::Again(_) => "again",
            NotesStep::Take => "take",
            NotesStep::Ack => "ack",
            NotesStep::Refuse => "refuse",
            NotesStep::Settle => "settle",
        }
    }
    fn turn(&self) -> bool {
        !matches!(
            self,
            NotesStep::Take | NotesStep::Ack | NotesStep::Refuse | NotesStep::Settle
        )
    }
}

/// A committed turn, as the fresh session replays it.
#[derive(Clone, Debug)]
enum Committed {
    Press(String),
    Type(String),
    Back,
    Open(String),
    /// A reply to the request released at this place in release order, with its method
    /// and URL.
    Deliver(usize, String, String, Reply),
    /// A reply delivered again to a spent capability: refused, so never committed.
    Again(Capability),
}

pub(crate) fn plan() -> Plan {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/notes/app.contract");
    contract::compile_path(std::path::Path::new(path)).unwrap()
}

/// The Notes engine and the committed turns that brought it where it is.
struct Notes<'p> {
    plan: &'p Plan,
    config: Config,
    host: Host,
    held: Option<Revision>,
    work: Vec<Work<Capability>>,
    /// Each outstanding request's place in release order.
    ordinals: Vec<usize>,
    /// Every request the engine released, in order.
    released: Vec<Work<Capability>>,
    spent: Vec<Capability>,
    committed: Vec<(Committed, String)>,
    based: bool,
    failures: Vec<Failure>,
    step: usize,
    stats: Stats,
}

fn verdict_text<T: std::fmt::Debug, E: std::fmt::Debug>(r: &Result<T, E>) -> String {
    match r {
        Ok(_) => "Accepted".into(),
        Err(e) => format!("{e:?}"),
    }
}

/// Run one committed turn on `e`, returning its verdict as text, or `None` when it names
/// something `e` does not hold.
fn apply(
    e: &mut CoreEngine,
    released: &mut Vec<Work<Capability>>,
    turn: &Committed,
) -> Option<String> {
    let find = |e: &mut CoreEngine, test_id: &str| match e.sync(Question::Find {
        test_id: test_id.into(),
    }) {
        Ok(Answered::Node(node)) => node,
        _ => None,
    };
    let send = |e: &mut CoreEngine, event: Event| {
        let posted = e.post(event);
        if posted != Verdict::Queued {
            return format!("{posted:?}");
        }
        format!("{:?}", e.run())
    };
    let verdict = match turn {
        Committed::Press(id) => {
            let node = find(e, id)?;
            send(e, Event::Press { node })
        }
        Committed::Type(text) => {
            let node = find(e, "title")?;
            send(
                e,
                Event::Text {
                    node,
                    text: text.clone(),
                },
            )
        }
        Committed::Back => send(e, Event::Back),
        Committed::Open(url) => verdict_text(&e.open(url).map_err(|r| r.reason)),
        Committed::Deliver(ordinal, method, url, reply) => {
            let w = released.get(*ordinal)?;
            if (&w.method, &w.url) != (method, url) {
                return Some(format!("released {} {}", w.method, w.url));
            }
            format!("{:?}", e.deliver(&w.capability, reply.clone()))
        }
        Committed::Again(cap) => format!("{:?}", e.deliver(cap, response(b"[]".to_vec()))),
    };
    released.extend(e.take_work());
    let _ = e.take_cancelled();
    Some(verdict)
}

impl<'p> Notes<'p> {
    fn new(plan: &'p Plan, config: &Config) -> Self {
        let mut host = Host::new(plan);
        host.engine.open("/").expect("Notes opens");
        if config.oracles.contains("revision") {
            host.engine.check = Some((0, vec![]));
        }
        if let Some(defect) = config.defect {
            seed(&mut host.engine, defect);
        }
        let mut n = Self {
            plan,
            config: config.clone(),
            host,
            held: None,
            work: vec![],
            ordinals: vec![],
            released: vec![],
            spent: vec![],
            committed: vec![],
            based: false,
            failures: vec![],
            step: 0,
            stats: Stats::default(),
        };
        n.released.extend(n.host.engine.take_work());
        n.work.extend(n.released.iter().cloned());
        n.ordinals.extend(0..n.released.len());
        n.exec(&NotesStep::Settle);
        n
    }

    fn fail(&mut self, oracle: &'static str, detail: String) {
        if self.config.oracles.contains(oracle) {
            self.failures.push(Failure {
                oracle,
                step: self.step,
                detail,
            });
        }
    }

    fn table(&self) -> TableCounters {
        self.host.engine.table_work().unwrap_or_default()
    }

    fn run(&mut self, step: &NotesStep) -> bool {
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.exec(step)));
        if let Err(e) = ran {
            let text = crate::kept_tests::panic_text(&e);
            self.fail("panic", format!("{}: {text}", step.rule()));
            return false;
        }
        self.failures.is_empty()
    }

    fn pick(&self, pick: usize, suffix: Option<&str>) -> Option<usize> {
        let matching: Vec<usize> = (0..self.work.len())
            .filter(|&i| suffix.is_none_or(|s| kind(&self.work[i]) == s))
            .collect();
        matching.get(pick % matching.len().max(1)).copied()
    }

    fn exec(&mut self, step: &NotesStep) {
        let before = self.table();
        // Finding a node numbers it for the host: a query before the turn, not the turn's.
        if let NotesStep::Press(id) | NotesStep::Type(id) = step {
            let id = if matches!(step, NotesStep::Type(_)) {
                "title"
            } else {
                id
            };
            let _ = self.host.engine.sync(Question::Find { test_id: id.into() });
        }
        let image_before = step.turn().then(|| image(&self.host));
        let depth_before = self.host.engine.entries.rows.len();
        let reply = matches!(step, NotesStep::Reply(..) | NotesStep::Fail(_));
        let rows_before = if reply && cfg!(debug_assertions) {
            self.shown_rows()
        } else {
            0
        };
        let turn = match step {
            NotesStep::Press(id) => Some(Committed::Press(id.clone())),
            NotesStep::Type(t) => Some(Committed::Type(t.clone())),
            NotesStep::Back => Some(Committed::Back),
            NotesStep::Open(url) => Some(Committed::Open(url.clone())),
            NotesStep::Reply(pick, suffix, body, _) => self.pick(*pick, Some(suffix)).map(|i| {
                let (w, o) = (&self.work[i], self.ordinals[i]);
                Committed::Deliver(o, w.method.clone(), w.url.clone(), response(body.clone()))
            }),
            NotesStep::Fail(pick) => self.pick(*pick, None).map(|i| {
                let w = &self.work[i];
                let failed = Reply::Failed {
                    kind: FailureKind::Network,
                    message: "offline".into(),
                };
                Committed::Deliver(self.ordinals[i], w.method.clone(), w.url.clone(), failed)
            }),
            NotesStep::Again(pick) => (!self.spent.is_empty()).then(|| {
                let cap = self.spent[pick % self.spent.len()].clone();
                Committed::Again(cap)
            }),
            NotesStep::Take => {
                if self.held.is_none() {
                    self.take();
                }
                None
            }
            NotesStep::Ack => {
                self.ack();
                None
            }
            NotesStep::Refuse => {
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
            NotesStep::Settle => {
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
        if let Some(turn) = turn {
            if let Committed::Deliver(ordinal, ..) = &turn {
                let i = (self.ordinals.iter())
                    .position(|o| o == ordinal)
                    .expect("a picked request");
                self.ordinals.remove(i);
                let w = self.work.remove(i);
                self.spent.push(w.capability);
            }
            let from = self.released.len();
            let verdict = apply(&mut self.host.engine, &mut self.released, &turn);
            self.work.extend(self.released[from..].iter().cloned());
            self.ordinals.extend(from..self.released.len());
            if let Some(verdict) = verdict {
                self.stats.turns += 1;
                // A reply is committed when it is spent; input when its turn ran.
                let committed = matches!(verdict.as_str(), "Accepted" | "CommitRefused");
                if matches!(turn, Committed::Again(_)) {
                    if verdict == "Accepted" {
                        self.fail(
                            "verdict",
                            format!("a spent capability was accepted: {turn:?}"),
                        );
                    }
                } else if committed {
                    self.committed.push((turn.clone(), verdict.clone()));
                }
                let work = minus(self.table(), before);
                self.cost_of_turn(step, &verdict, work, depth_before, rows_before);
                if verdict != "Accepted" {
                    *self.stats.refused.entry(verdict.clone()).or_default() += 1;
                    let after = image(&self.host);
                    if let Some(d) = differ(image_before.as_ref().unwrap(), &after) {
                        self.fail("refusal", format!("{} {verdict}: {d}", step.rule()));
                    }
                }
            }
        }
        if let Some((_, found)) = self.host.engine.check.as_mut() {
            let found: Vec<String> = found.drain(..).collect();
            for d in found {
                self.fail("revision", d);
            }
        }
        self.step += 1;
    }

    /// Notes' laws (LLP 1190 C9.2): a press to the detail, Back and a typed character
    /// render and reconcile one row; a reply renders the rows it changes.
    fn cost_of_turn(
        &mut self,
        step: &NotesStep,
        verdict: &str,
        work: TableCounters,
        depth_before: usize,
        rows_before: usize,
    ) {
        if !cfg!(debug_assertions) || verdict != "Accepted" {
            return;
        }
        // A reply reconciles the rows it removes as well as those it shows.
        let rows = self.shown_rows().max(rows_before) as u64;
        // Every note column reads the title, which follows the top entry: a push, a pop,
        // an open or a typed character renders each column of the stack at most once.
        let depth = self.host.engine.entries.rows.len().max(depth_before) as u64;
        let (rendered, reconciled) = match step {
            NotesStep::Type(_) | NotesStep::Press(_) | NotesStep::Back => (depth, depth),
            NotesStep::Open(_) => (depth + 1, depth + 1),
            _ => (rows + depth, 2 * rows + depth),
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
        if !over.is_empty() {
            let what = format!("{} {verdict}: {}", step.rule(), over.join(", "));
            self.fail("cost", format!("{what}; {work:?}"));
        }
    }

    /// The listed notes the session shows a row for, read without numbering any node.
    fn shown_rows(&mut self) -> usize {
        let e = &self.host.engine;
        let (Some(session), Some(exact_plan::Value::List(list))) =
            (e.session.as_ref(), resource_named(e, "list"))
        else {
            return 0;
        };
        (list.iter().filter_map(note_of))
            .filter(|(id, _)| session.target(&format!("row-{id}")).is_some())
            .count()
    }

    fn take(&mut self) -> bool {
        let before = self.table();
        let r = match self.host.engine.take_revision() {
            Ok(Some(r)) => r,
            Ok(None) => return false,
            Err(e) => {
                self.fail("revision", format!("take refused: {e}"));
                return false;
            }
        };
        let work = minus(self.table(), before);
        self.stats.revisions += 1;
        self.stats.costed += usize::from(self.based);
        let structural = r
            .nodes
            .iter()
            .any(|n| self.host.scene.item(n.node).is_none())
            || r.removals
                .iter()
                .any(|x| x.table == exact_scene::Table::Node as u32);
        self.stats.structural += usize::from(structural && self.based);
        if cfg!(debug_assertions) && self.based {
            let c = changed(&r);
            let mut over = vec![];
            if work.whole_projections > 0 {
                over.push(format!("whole_projections {}", work.whole_projections));
            }
            // Each covered note column's title field is rebuilt, its record unchanged.
            let depth = self.host.engine.entries.rows.len() as u64;
            if work.sites_projected > c + 2 + depth {
                over.push(format!(
                    "sites_projected {} > {c} + 2 + {depth}",
                    work.sites_projected
                ));
            }
            if work.entries_compared > 14 * (c + depth) + 32 {
                over.push(format!(
                    "entries_compared {} > 14 * ({c} + {depth}) + 32",
                    work.entries_compared
                ));
            }
            if !over.is_empty() {
                let what = format!(
                    "revision {} ({c} changed): {}",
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
        let h = r.header;
        let receipt = Acknowledgement::new(h.session, h.revision, h.generation);
        let before = self.table();
        let v = self.host.engine.acknowledge(receipt);
        let visits = minus(self.table(), before).acknowledgement_visits;
        if visits > 1 {
            self.fail("cost", format!("an acknowledgement visits {visits}"));
        }
        if v != Verdict::Accepted {
            self.fail("verdict", format!("acknowledging {}: {v:?}", h.revision));
        }
        self.based = true;
        if let Some(d) = shown_agrees(&self.host) {
            self.fail("state", d);
        }
    }

    /// The fresh session, brought here by the committed turns alone and published once,
    /// against the scene the host holds and what the session retains.
    fn check_state(&mut self) {
        self.stats.states += 1;
        let mut cold = Host::new(self.plan);
        let mut released = vec![];
        if let Err(e) = cold.engine.open("/") {
            return self.fail("state", format!("the fresh session opens: {e:?}"));
        }
        // A defect in the engine is in every session.
        if let Some(defect) = self.config.defect {
            seed(&mut cold.engine, defect);
        }
        released.extend(cold.engine.take_work());
        for (turn, verdict) in &self.committed {
            match apply(&mut cold.engine, &mut released, turn) {
                Some(v) if &v == verdict => {}
                v => {
                    let what = format!("{turn:?}: live {verdict}, fresh {v:?}");
                    return self.fail("verdict", what);
                }
            }
        }
        if let Err(e) = settle(&mut cold) {
            return self.fail("state", format!("the fresh session: {e}"));
        }
        if let Some(d) = first_difference(&seen(&mut self.host), &seen(&mut cold)) {
            self.fail("state", format!("fresh session {d}"));
        }
        match canonical(self.plan, &mut cold) {
            Ok(Some(mut built)) => {
                self.stats.rebuilt += 1;
                if let Some(d) = first_difference(&seen(&mut self.host), &seen(&mut built)) {
                    self.fail("state", format!("rebuilt session {d}"));
                }
            }
            Ok(None) => {}
            Err(e) => self.fail("state", format!("the rebuilt session: {e}")),
        }
        if let Some(d) = kept_projection(&self.host.engine) {
            self.fail("state", format!("kept projection {d}"));
        }
    }
}

/// A resource's value by its name.
fn resource_named<'a>(e: &'a CoreEngine, name: &str) -> Option<&'a exact_plan::Value> {
    let i = (e.plan.resources.iter()).position(|r| e.plan.str(r.name).ends_with(name))?;
    e.session.as_ref()?.resource_value(i)
}

/// A note record's id and title, as a reply carries them.
fn note_of(v: &exact_plan::Value) -> Option<(String, String)> {
    let exact_plan::Value::Record(fields) = v else {
        return None;
    };
    let [exact_plan::Value::Number(id), title] = &fields[..] else {
        return None;
    };
    Some((format!("{id}"), title.as_str()?.to_string()))
}

fn json_body(id: &str, title: &str) -> String {
    format!(
        "{{\"id\":{id},\"title\":{}}}",
        serde_json::to_string(title).unwrap()
    )
}

/// Read a note list from a mounted `NotesList` screen (`list` resource).
fn mounted_list(e: &CoreEngine) -> Option<Vec<(String, String)>> {
    let exact_plan::Value::List(rows) = resource_named(e, "list")? else {
        return None;
    };
    rows.iter().map(note_of).collect()
}

/// Read the mounted `NoteDetail` title field value without numbering any node.
fn mounted_title(e: &CoreEngine) -> Option<String> {
    let session = e.session.as_ref()?;
    let node = session.target("title")?;
    let reader = session.reader();
    let props = reader.get(node)?.properties;
    props
        .owned(exact_core::scene_delta::StringProperty::Value)
        .ok()
        .flatten()
}

/// A fresh session built from `state`'s committed values rather than its history: opened,
/// its list delivered in one reply, its router set in one turn, the open note's reply
/// delivered, the draft typed and a failed save failed again, then settled. Every kept
/// occurrence is then a first render. `None` for a state this cannot build: stacked screen
/// visits with independent local state, or a failed save this note cannot send again.
fn canonical(plan: &Plan, state: &mut Host) -> Result<Option<Host>, String> {
    let e = &state.engine;
    let router = {
        let (routes, value) = (e.session.as_ref())
            .and_then(|s| s.route())
            .ok_or("no router")?;
        routes.router(value).ok_or("an invalid router")?
    };
    let top = exact_route::top(&router).ok_or("no top visit")?;
    let open = (top.name == "note")
        .then(|| top.params.get("id").cloned())
        .flatten()
        .unwrap_or_default();
    let note_visits: usize = router
        .tabs
        .iter()
        .flat_map(|t| t.stack.iter())
        .filter(|v| v.name == "note")
        .count();
    let notes_visits: usize = router
        .tabs
        .iter()
        .flat_map(|t| t.stack.iter())
        .filter(|v| v.name == "notes")
        .count();
    // Screen-local state/resources belong to each mounted visit; only rebuild single-screen
    // stacks where the canonical sequence uniquely determines every mounted screen.
    if note_visits > 1 || (note_visits == 1 && open.is_empty()) || notes_visits > 1 {
        return Ok(None);
    }
    let list_rows = if notes_visits == 1 {
        match mounted_list(e) {
            Some(rows) => Some(rows),
            None => return Ok(None),
        }
    } else {
        None
    };
    // Read without numbering a node of the live session.
    let detail = resource_named(e, "detail").cloned();
    let failed_save = (e.session.as_ref()).is_some_and(|s| s.target("error").is_some());
    let detail_title = if !open.is_empty() {
        mounted_title(e)
    } else {
        None
    };
    if failed_save && open.is_empty() {
        return Ok(None);
    }
    let mut h = Host::new(plan);
    h.engine.open("/").map_err(|e| format!("{e:?}"))?;
    let mut work = h.engine.take_work();
    if let Some(rows) = list_rows {
        let rows: Vec<String> = rows
            .iter()
            .map(|(id, title)| json_body(id, title))
            .collect();
        let body = format!("[{}]", rows.join(",")).into_bytes();
        let get = (work.iter())
            .position(|w| kind(w) == "list")
            .ok_or("no list request")?;
        let v = h
            .engine
            .deliver(&work.remove(get).capability, response(body));
        if v != Verdict::Accepted {
            return Err(format!("the list reply: {v:?}"));
        }
    }
    if h.engine.set_router(router) != Verdict::Accepted {
        return Err("setting the router".into());
    }
    work.extend(h.engine.take_work());
    let _ = h.engine.take_cancelled();
    let note = detail
        .as_ref()
        .and_then(note_of)
        .filter(|_| !open.is_empty());
    let send = |h: &mut Host, test_id: &str, text: Option<&str>| {
        let Ok(Answered::Node(Some(node))) = h.engine.sync(Question::Find {
            test_id: test_id.into(),
        }) else {
            return Err(format!("{test_id} is not shown"));
        };
        let event = match text {
            Some(t) => Event::Text {
                node,
                text: t.into(),
            },
            None => Event::Press { node },
        };
        h.engine.post(event);
        match h.engine.run() {
            Verdict::Accepted => Ok(()),
            v => Err(format!("{test_id}: {v:?}")),
        }
    };
    if let Some((id, title)) = &note {
        let path = format!("/notes/{open}");
        let get = (work.iter())
            .position(|w| w.method == "GET" && w.url.ends_with(&path))
            .ok_or("no request for the open note")?;
        let body = json_body(id, title).into_bytes();
        let v = h
            .engine
            .deliver(&work.remove(get).capability, response(body));
        if v != Verdict::Accepted {
            return Err(format!("the note reply: {v:?}"));
        }
    }
    if let Some(title) = detail_title.as_deref() {
        let loaded_title = note.as_ref().map(|(_, t)| t.as_str()).unwrap_or("");
        if title != loaded_title {
            let shown = h.engine.sync(Question::Find {
                test_id: "title".into(),
            });
            if !matches!(shown, Ok(Answered::Node(Some(_)))) {
                return Ok(None);
            }
            send(&mut h, "title", Some(title))?;
        }
    }
    if failed_save {
        send(&mut h, "save", None)?;
        // A save that sends nothing: the failure was of a note loaded before.
        let Some(save) = (h.engine.take_work().into_iter()).find(|w| kind(w) == "save") else {
            return Ok(None);
        };
        let failed = Reply::Failed {
            kind: FailureKind::Network,
            message: "offline".into(),
        };
        h.engine.deliver(&save.capability, failed);
    }
    settle(&mut h)?;
    Ok(Some(h))
}

/// A request's kind by its method and path: the list, a note, or a save.
fn kind(w: &Work<Capability>) -> &'static str {
    match (w.method.as_str(), w.url.ends_with("/notes")) {
        ("GET", true) => "list",
        ("GET", false) => "note",
        _ => "save",
    }
}

fn list_body(rows: &[Row]) -> Vec<u8> {
    body(rows)
}

fn note_body(id: &str, title: &str) -> Vec<u8> {
    format!("{{\"id\":{id},\"title\":\"{title}\"}}").into_bytes()
}

/// The next step, chosen against what the live engine holds.
fn propose(rng: &mut Rng, n: &Notes<'_>, basis: &mut Vec<Row>, ids: &mut i64) -> NotesStep {
    let ids_shown: Vec<i64> = basis.iter().map(|r| r.0).collect();
    let released = |k: &str| n.work.iter().any(|w| kind(w) == k);
    loop {
        return match rng.below(100) {
            0..=13 if !ids_shown.is_empty() => {
                NotesStep::Press(format!("row-{}", ids_shown[rng.below(ids_shown.len())]))
            }
            14..=23 => {
                let words = ["Note", "x", "a b", "", "Note 1x", "renamed"];
                NotesStep::Type(format!("{}{}", words[rng.below(6)], rng.below(100)))
            }
            24 => NotesStep::Type("x".repeat(20 << 20)),
            25..=28 => NotesStep::Press("save".into()),
            29..=34 => NotesStep::Back,
            35..=37 => {
                let urls = ["/", "/notes/1", "/notes/2", "/notes/77", "/nowhere"];
                NotesStep::Open(urls[rng.below(urls.len())].into())
            }
            38 => NotesStep::Press("not-found-home".into()),
            39..=52 if released("list") => {
                let (rows, rule) = edit(rng, basis, ids, false);
                *basis = rows.clone();
                NotesStep::Reply(rng.below(3), "list", list_body(&rows), rule)
            }
            53..=60 if released("note") => {
                let w = &n.work[n.pick(rng.below(3), Some("note")).unwrap()];
                let id = w.url.rsplit('/').next().unwrap_or("0").to_string();
                let title = basis
                    .iter()
                    .find(|r| r.0.to_string() == id)
                    .map_or("missing".to_string(), |r| r.1.clone());
                NotesStep::Reply(rng.below(3), "note", note_body(&id, &title), "note-reply")
            }
            61..=64 if released("save") => {
                NotesStep::Reply(rng.below(3), "save", note_body("1", "saved"), "save-reply")
            }
            65..=67 => NotesStep::Fail(rng.below(4)),
            68..=69 => NotesStep::Again(rng.below(8)),
            70..=79 => NotesStep::Take,
            80..=87 => NotesStep::Ack,
            88..=89 => NotesStep::Refuse,
            90..=99 => NotesStep::Settle,
            _ => continue,
        };
    }
}

pub(crate) fn generate(
    plan: &Plan,
    seed: u64,
    len: usize,
    config: &Config,
) -> (Vec<NotesStep>, Vec<Failure>, Stats) {
    let mut rng = Rng(seed);
    let mut n = Notes::new(plan, config);
    let (mut steps, mut basis, mut ids) = (vec![], vec![], 0);
    while steps.len() < len {
        let step = propose(&mut rng, &n, &mut basis, &mut ids);
        let ok = n.run(&step);
        steps.push(step);
        if !ok {
            break;
        }
    }
    if n.failures.is_empty() {
        n.run(&NotesStep::Settle);
        steps.push(NotesStep::Settle);
    }
    (steps, n.failures, n.stats)
}

pub(crate) fn replay(plan: &Plan, steps: &[NotesStep], config: &Config) -> Vec<Failure> {
    let mut n = Notes::new(plan, config);
    for s in steps {
        if !n.run(s) {
            return n.failures;
        }
    }
    n.run(&NotesStep::Settle);
    n.failures
}

pub(crate) fn campaign(
    sequences: u64,
    len: usize,
    base: u64,
    config: &Config,
    shrinking: bool,
) -> (Vec<String>, Stats, u64) {
    let plan = plan();
    let (mut report, mut stats, mut runs) = (vec![], Stats::default(), 0);
    for k in 0..sequences {
        let seed = base.wrapping_mul(1_000_033).wrapping_add(k);
        let (steps, failures, s) = generate(&plan, seed, len, config);
        runs += 1;
        stats.add(&s);
        let Some(first) = failures.first() else {
            continue;
        };
        let at = first.step.min(steps.len() - 1);
        let mut line = format!(
            "Notes seed {seed} step {} oracle {} rule {}\n  {}",
            first.step,
            first.oracle,
            steps[at].rule(),
            first.detail.chars().take(600).collect::<String>(),
        );
        if shrinking {
            let (oracle, want) = (first.oracle, signature(&first.detail));
            let still = |s: &[NotesStep]| {
                (replay(&plan, s, config).iter())
                    .any(|f| f.oracle == oracle && signature(&f.detail) == want)
            };
            let mut minimal = ddmin(steps[..=at].to_vec(), &still);
            // Then the rows of each list reply, one at a time from the end.
            for i in 0..minimal.len() {
                let NotesStep::Reply(p, "list", body, r) = &minimal[i] else {
                    continue;
                };
                let (p, r) = (*p, *r);
                let mut rows: Vec<serde_json::Value> = serde_json::from_slice(body).unwrap();
                let mut j = rows.len();
                while j > 0 {
                    j -= 1;
                    let mut fewer = rows.clone();
                    fewer.remove(j);
                    let mut trial = minimal.clone();
                    let bytes = serde_json::to_vec(&fewer).unwrap();
                    trial[i] = NotesStep::Reply(p, "list", bytes, r);
                    if still(&trial) {
                        minimal = trial;
                        rows = fewer;
                    }
                }
            }
            let shown: Vec<String> = (minimal.iter())
                .map(|s| match s {
                    NotesStep::Type(t) if t.len() > 64 => format!("Type({} bytes)", t.len()),
                    NotesStep::Reply(p, k, b, r) => {
                        format!("Reply({p}, {k}, {}, {r})", String::from_utf8_lossy(b))
                    }
                    s => format!("{s:?}"),
                })
                .collect();
            let again = replay(&plan, &minimal, config);
            let same = again.iter().find(|f| signature(&f.detail) == want);
            let detail = same.map(|f| f.detail.clone()).unwrap_or_default();
            let detail: String = detail.chars().take(600).collect();
            line += &format!("\n  minimal [{}]\n  then {detail}", shown.join(", "));
        }
        report.push(line);
    }
    (report, stats, runs)
}

#[test]
fn generated_notes_turns_agree_with_a_fresh_session() {
    let sequences = env("EXACT_FUZZ_SEQUENCES", 4);
    let len = env("EXACT_FUZZ_STEPS", 200) as usize;
    let base = env("EXACT_FUZZ_SEED", 1);
    let shrinking = env("EXACT_FUZZ_SHRINK", 1) == 1;
    let config = Config::default();
    let (report, stats, runs) = campaign(sequences, len, base, &config, shrinking);
    println!(
        "FUZZ notes sequences {runs} {stats:?} failures {}",
        report.len()
    );
    for line in &report {
        println!("FUZZ {line}");
    }
    assert!(report.is_empty(), "{}", report.join("\n"));
}

/// The list reply and a press to a note committed before one take: its publication's work
/// at each size.
#[test]
#[ignore = "a probe"]
fn probe_reply_and_press_in_one_revision() {
    let plan = plan();
    for n in [10i64, 100, 1000] {
        let mut s = Notes::new(&plan, &Config::default());
        let rows: Vec<Row> = (1..=n).map(|i| (i, format!("Note {i}"))).collect();
        s.run(&NotesStep::Reply(0, "list", list_body(&rows), "probe"));
        s.run(&NotesStep::Press("row-1".into()));
        let before = s.table();
        s.run(&NotesStep::Take);
        let w = minus(s.table(), before);
        let c = s.held.as_ref().map_or(0, changed);
        println!(
            "PROBE notes n {n}: changed {c} sites {} entries {} whole {} shifted {}",
            w.sites_projected, w.entries_compared, w.whole_projections, w.positions_shifted
        );
    }
}

/// A typed text over the string limit, refused at commit after a run of navigation with no
/// take between: the refusal leaves the host numbers as they were.
#[test]
fn a_refused_huge_text_after_untaken_navigation_keeps_the_host_numbers() {
    let plan = plan();
    let list = list_body(&[(2, "note 206".into()), (6, "a 772".into())]);
    let steps = [
        NotesStep::Reply(2, "list", list, "fresh"),
        NotesStep::Press("row-6".into()),
        NotesStep::Open("/".into()),
        NotesStep::Press("row-6".into()),
        NotesStep::Open("/notes/77".into()),
        NotesStep::Press("row-6".into()),
        NotesStep::Press("row-2".into()),
        NotesStep::Type("x".repeat(20 << 20)),
    ];
    let found = replay(&plan, &steps, &Config::default());
    let found: Vec<_> = found.iter().map(|f| (f.oracle, &f.detail)).collect();
    assert!(found.is_empty(), "{found:#?}");
}

/// The cost probe counts every listed row and numbers none: a 1,000-row reply's rows are
/// all counted, and a builder that numbers the created rows out of the walk's order is
/// refused by the revision oracle, as it would not be had the probe numbered the rows first.
#[test]
fn the_cost_probe_counts_every_row_and_numbers_none() {
    let plan = plan();
    let rows: Vec<Row> = (1..=1000).map(|i| (i, format!("Note {i}"))).collect();
    let mut s = Notes::new(&plan, &Config::default());
    s.run(&NotesStep::Reply(0, "list", list_body(&rows), "probe"));
    assert_eq!(s.shown_rows(), 1000);
    let config = Config {
        oracles: ["revision"].into_iter().collect(),
        defect: Some("misnumbered"),
    };
    // The third list's rows reuse the first's slots, so the take issues their numbers.
    let fresh: Vec<Row> = (4..=6).map(|i| (i, format!("Note {i}"))).collect();
    let steps = [
        NotesStep::Reply(0, "list", list_body(&rows[..3]), "probe"),
        NotesStep::Settle,
        NotesStep::Press("row-1".into()),
        NotesStep::Reply(0, "note", note_body("1", "Note 1"), "probe"),
        NotesStep::Press("save".into()),
        NotesStep::Reply(0, "save", note_body("1", "saved"), "probe"),
        NotesStep::Reply(0, "list", list_body(&[]), "probe"),
        NotesStep::Settle,
        NotesStep::Press("save".into()),
        NotesStep::Reply(0, "save", note_body("1", "saved"), "probe"),
        NotesStep::Settle,
        NotesStep::Reply(0, "list", list_body(&fresh), "probe"),
        NotesStep::Take,
    ];
    let quiet = replay(&plan, &steps, &Config::default());
    assert!(quiet.is_empty(), "{quiet:#?}");
    let found = replay(&plan, &steps, &config);
    assert!(!found.is_empty(), "the misnumbered rows pass");
}

/// A press to the detail and Back on an acknowledged list: each revision's work at each
/// size.
#[test]
#[ignore = "a probe"]
fn probe_press_and_back() {
    let plan = plan();
    let quiet = Config {
        oracles: BTreeSet::new(),
        defect: None,
    };
    for n in [10i64, 1000, 10_000] {
        let mut s = Notes::new(&plan, &quiet);
        let rows: Vec<Row> = (1..=n).map(|i| (i, format!("Note {i}"))).collect();
        s.run(&NotesStep::Reply(0, "list", list_body(&rows), "probe"));
        for _ in 0..4 {
            s.run(&NotesStep::Take);
            s.run(&NotesStep::Ack);
        }
        for (what, step) in [
            ("press", NotesStep::Press("row-1".into())),
            ("back", NotesStep::Back),
        ] {
            s.run(&step);
            let before = s.table();
            s.run(&NotesStep::Take);
            let w = minus(s.table(), before);
            println!(
                "PROBE notes {what} n {n}: sites {} entries {} whole {}",
                w.sites_projected, w.entries_compared, w.whole_projections
            );
            s.run(&NotesStep::Ack);
        }
    }
}
