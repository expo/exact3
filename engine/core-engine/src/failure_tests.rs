//! A failed operation leaves nothing a later operation can observe. Each row runs a prefix,
//! one operation made to fail, and the next accepted operation; its control runs the same
//! prefix and next operation without the failed one. Host node numbers, names and `Find`,
//! slots, the session journal, mounted rows, pending properties, the reader and the applied
//! scene must be equal after the failure and after the next operation.
use super::*;
use crate::work_tests::test_host;
use exact_scene::Snapshot;

pub(crate) const FIXTURE: &str = r##"routes nav
  home "/"
  detail "/items/:id"
component App
  state rows = ["a", "b"]
  state name = "first"
  state label = "label"
  action edit(v: string)
    rows = v == "dup" ? ["a", "a"] : [v, "b"]
  action rename(v: string)
    name = v
  action relabel(v: string)
    label = v
  view
    view
      text "edit" input=edit testId="edit"
      text "rename" input=rename testId="rename"
      text "relabel" input=relabel testId="relabel"
      text label aria-label=`${label}${label}${label}${label}` testId=name
      for row in rows key=row
        text row testId="row"
"##;

#[derive(Clone, Debug)]
pub(crate) enum Op {
    Open(&'static str),
    Type(&'static str, String),
    Press(&'static str),
    PressNode(u32),
    ShownStale(&'static str),
    Clock(f64),
    Resize(f32),
    Scroll(&'static str),
    Back,
    Take,
    Present,
    Refuse,
    StaleReceipt,
    ForeignReceipt,
}

pub(crate) struct Host<'p> {
    pub engine: CoreEngine<'p>,
    pub scene: Snapshot,
    pub last: Option<Acknowledgement>,
}

impl<'p> Host<'p> {
    pub fn new(plan: &'p Plan) -> Self {
        let viewport = Viewport {
            width: 320.,
            height: 640.,
            font: 16.,
        };
        Self {
            engine: CoreEngine::new(plan, 7, test_host(viewport)).unwrap(),
            scene: Snapshot::default(),
            last: None,
        }
    }

    fn node(&mut self, name: &str) -> u32 {
        match self.engine.sync(Question::Find {
            test_id: name.into(),
        }) {
            Ok(Answered::Node(Some(node))) => node,
            other => panic!("{name}: {other:?}"),
        }
    }

    fn send(&mut self, event: Event) -> String {
        format!("{:?}", (self.engine.post(event), self.engine.run()))
    }

    /// Apply one operation and report its outcome.
    pub fn apply(&mut self, op: &Op) -> String {
        let receipt =
            |h: exact_scene::Header| Acknowledgement::new(h.session, h.revision, h.generation);
        match op {
            Op::Open(url) => format!("{:?}", self.engine.open(url).map_err(|e| e.reason)),
            Op::Type(name, text) => {
                let node = self.node(name);
                self.send(Event::Text {
                    node,
                    text: text.clone(),
                })
            }
            Op::Press(name) => {
                let node = self.node(name);
                self.send(Event::Press { node })
            }
            Op::PressNode(node) => self.send(Event::Press { node: *node }),
            Op::ShownStale(name) => {
                let node = self.node(name);
                let generation = self.scene.item(node).map_or(0, |i| i.node.generation);
                self.send(Event::Shown {
                    revision: self.scene.header.revision,
                    generation: generation + 1,
                    input: Box::new(Event::Text {
                        node,
                        text: "stale".into(),
                    }),
                })
            }
            Op::Clock(by) => self.send(Event::Clock { by_ms: Some(*by) }),
            Op::Resize(width) => format!(
                "{:?}",
                self.engine.resize(Viewport {
                    width: *width,
                    height: 640.,
                    font: 16.,
                })
            ),
            Op::Scroll(name) => {
                let node = self.node(name);
                self.send(Event::Scroll {
                    node,
                    motion: ScrollMotion::End,
                    position: None,
                })
            }
            Op::Back => self.send(Event::Back),
            Op::Take => match self.engine.take_revision() {
                Ok(Some(revision)) => {
                    let applied = self.scene.apply(&revision);
                    self.last = Some(receipt(revision.header));
                    format!("taken {} {applied:?}", revision.header.revision)
                }
                other => format!("{other:?}"),
            },
            Op::Present => {
                let taken = self.apply(&Op::Take);
                let shown = self.last.take().map(|r| self.engine.acknowledge(r));
                format!("{taken} {shown:?}")
            }
            Op::Refuse => {
                let h = self.scene.header;
                let r = Acknowledgement::new(7, h.revision + 9, h.generation);
                format!("{:?}", self.engine.refuse(r))
            }
            Op::StaleReceipt => {
                let h = self.scene.header;
                let r = Acknowledgement::new(7, h.revision + 9, h.generation);
                format!("{:?}", self.engine.acknowledge(r))
            }
            Op::ForeignReceipt => {
                let h = self.scene.header;
                let r = Acknowledgement::new(h.session, h.revision, h.generation ^ 1);
                format!("{:?}", self.engine.acknowledge(r))
            }
        }
    }

    /// Everything a later operation can read, including state behind the interface.
    pub fn observe(&mut self, plan: &Plan, publish: bool) -> String {
        let mut seen = String::new();
        for name in plan.strings.iter() {
            let found = self.engine.sync(Question::Find {
                test_id: name.into(),
            });
            if !matches!(found, Ok(Answered::Node(None)) | Err(_)) {
                seen += &format!("find {name:?} {found:?}\n");
            }
        }
        for node in 1..16 {
            seen += &format!(
                "text {node} {:?}\n",
                self.engine.sync(Question::Text { node })
            );
        }
        seen += &format!("url {}\n", self.engine.url());
        if let Some(session) = &self.engine.session {
            for slot in 0..plan.slots.len() {
                let id = exact_plan::SlotsId(slot as u32);
                seen += &format!("slot {slot} {:?}\n", session.slot(id));
            }
            seen += &format!("journal {:?}\n", session.journal());
            let reader = session.reader();
            for i in 0..reader.len() {
                seen += &format!(
                    "reader {:?}\n",
                    reader
                        .node_at(i)
                        .map(|n| (n.id, n.text, n.properties, n.layout))
                );
            }
        }
        if !publish {
            return seen;
        }
        // Publishing shows the pending properties and the host numbers they carry.
        let taken = match self.engine.take_revision() {
            Ok(Some(mut revision)) => {
                let applied = self.scene.apply(&revision);
                let h = revision.header;
                let shown =
                    self.engine
                        .acknowledge(Acknowledgement::new(7, h.revision, h.generation));
                // Each construction has its own document generation.
                revision.header.generation = 0;
                format!("{revision:?} {applied:?} {shown:?}")
            }
            other => format!("{other:?}"),
        };
        let mut header = self.scene.header;
        header.generation = 0;
        seen += &format!(
            "revision {taken}\nscene {header:?} {:?}\n",
            self.scene.tables()
        );
        seen
    }

    fn turns(&self) -> Vec<Turn> {
        self.engine.turns(0)
    }
}

/// One row: prefix, the failing operation, and the next accepted operation.
pub(crate) struct Row {
    pub name: String,
    pub prefix: Vec<Op>,
    pub failing: Op,
    pub next: Vec<Op>,
    /// Take a revision when observing just after the failure. A row whose failure is a
    /// publication observes without one, so the control publishes nothing either.
    pub publish: bool,
}

/// Run a row and its control, returning the first observable difference.
pub(crate) fn difference(plan: &Plan, row: &Row) -> Result<String, String> {
    let mut failed = Host::new(plan);
    let mut control = Host::new(plan);
    for op in &row.prefix {
        let (a, b) = (failed.apply(op), control.apply(op));
        assert_eq!(a, b, "{}: prefix {op:?}", row.name);
    }
    let before = failed.turns().len();
    let outcome = failed.apply(&row.failing);
    let failed_records = failed.turns().len() - before;
    let mut journal = failed.turns();
    journal.drain(before..before + failed_records);
    let after = |turns: Vec<Turn>| {
        turns
            .into_iter()
            .map(|mut t| {
                t.index = 0;
                format!("{t:?}")
            })
            .collect::<Vec<_>>()
    };
    let (a, b) = (
        failed.observe(plan, row.publish),
        control.observe(plan, row.publish),
    );
    if a != b {
        return Err(first_line(&a, &b, "after the failure"));
    }
    if after(journal) != after(control.turns()) {
        return Err("turn journal after the failure".into());
    }
    for op in &row.next {
        let (x, y) = (failed.apply(op), control.apply(op));
        if x != y {
            return Err(format!("next {op:?}: failed run {x}, control {y}"));
        }
    }
    let (a, b) = (failed.observe(plan, true), control.observe(plan, true));
    if a != b {
        return Err(first_line(&a, &b, "after the next operation"));
    }
    Ok(outcome)
}

fn first_line(a: &str, b: &str, when: &str) -> String {
    let (x, y) = a
        .lines()
        .zip(b.lines())
        .find(|(x, y)| x != y)
        .unwrap_or(("<length>", "<length>"));
    let clip = |s: &str| s.chars().take(400).collect::<String>();
    format!("{when}: failed run {}\n control {}", clip(x), clip(y))
}

/// The operations of the matrix, each with the ways it can fail.
pub(crate) fn rows() -> Vec<Row> {
    let long = "x".repeat(20 << 20);
    let opened = vec![Op::Open("/"), Op::Present];
    let typed = |name: &'static str, text: &str| Op::Type(name, text.into());
    let mut rows = Vec::new();
    let mut add = |name: &str, prefix: &[Op], failing: Op, next: &[Op]| {
        rows.push(Row {
            name: name.into(),
            prefix: prefix.to_vec(),
            failing,
            next: next.to_vec(),
            publish: true,
        });
    };
    let after = [
        typed("edit", "c"),
        Op::Present,
        typed("rename", "second"),
        Op::Present,
    ];
    add(
        "cold open, refused URL",
        &[],
        Op::Open("/missing"),
        &[Op::Open("/"), Op::Present],
    );
    add(
        "routed open, refused URL",
        &opened,
        Op::Open("/nowhere/at/all"),
        &after,
    );
    add("press, no handler", &opened, Op::Press("row"), &after);
    add("press, unknown node", &opened, Op::PressNode(4096), &after);
    add(
        "text, trapping slot value",
        &opened,
        typed("edit", &long),
        &after,
    );
    add(
        "text, refused property binding",
        &opened,
        typed("relabel", &long),
        &after,
    );
    add(
        "shown text, stale generation",
        &opened,
        Op::ShownStale("edit"),
        &after,
    );
    add("clock, negative", &opened, Op::Clock(-1.), &after);
    add("clock, not finite", &opened, Op::Clock(f64::NAN), &after);
    add("resize, not finite", &opened, Op::Resize(f32::NAN), &after);
    add(
        "scroll, not a scroller",
        &opened,
        Op::Scroll("edit"),
        &after,
    );
    add(
        "acknowledge, stale receipt",
        &opened,
        Op::StaleReceipt,
        &after,
    );
    add(
        "acknowledge, foreign generation",
        &opened,
        Op::ForeignReceipt,
        &after,
    );
    add(
        "presenter refusal, stale receipt",
        &opened,
        Op::Refuse,
        &after,
    );
    let first = [Op::Open("/"), Op::Present];
    add("back, before the document opens", &[], Op::Back, &first);
    let unpublished = [Op::Open("/"), Op::Present, typed("edit", "c")];
    let replaced = [typed("edit", "d"), Op::Present];
    add(
        "keyed replace, refused value, unpublished row",
        &unpublished,
        typed("edit", &long),
        &replaced,
    );
    add(
        "rename, refused binding",
        &opened,
        typed("relabel", &long),
        &[typed("rename", "third"), Op::Present],
    );
    rows
}

#[test]
fn a_failed_operation_leaves_nothing_a_later_operation_observes() {
    let plan = contract::compile(FIXTURE).unwrap();
    let rows = rows();
    let mut refused = Vec::new();
    let mut failures = Vec::new();
    for row in &rows {
        match difference(&plan, row) {
            Ok(outcome) if outcome.contains("Accepted") || outcome.starts_with("Ok") => failures
                .push(format!(
                    "{}: the operation did not fail: {outcome}",
                    row.name
                )),
            Ok(outcome) => refused.push(format!("{}: {outcome}", row.name)),
            Err(found) => failures.push(format!("{}: {found}", row.name)),
        }
    }
    for line in &refused {
        println!("equal after {line}");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(
        refused.len(),
        rows.len(),
        "every row's operation fails and is compared"
    );
}

#[test]
fn replacing_duplicate_keyed_rows_deletes_every_occurrence() {
    let plan = contract::compile(
        r#"component App
  state rows = ["b"]
  action edit(v: string)
    rows = v == "dup" ? ["a", "a"] : v == "one" ? ["a"] : []
  view
    view
      text "edit" input=edit testId="edit"
      for row in rows key=row
        text row testId="row"
"#,
    )
    .unwrap();
    let mut host = Host::new(&plan);
    host.apply(&Op::Open("/"));
    for (input, want) in [
        ("dup", vec!["a", "a"]),
        ("one", vec!["a"]),
        ("none", vec![]),
    ] {
        let outcome = host.apply(&Op::Type("edit", input.into()));
        assert_eq!(outcome, "(Queued, Accepted)", "{input}");
        host.apply(&Op::Present);
        let Ok(Answered::Texts(all)) = host.engine.sync(Question::Text { node: 1 }) else {
            panic!("texts")
        };
        let rows: Vec<_> = all.iter().skip(1).map(String::as_str).collect();
        assert_eq!(rows, want, "{input}");
        assert_eq!(host.scene.tables().items.len(), 2 + want.len(), "{input}");
    }
}

#[test]
fn a_routed_open_settles_at_the_time_sampled_when_its_turn_began() {
    let plan = contract::compile(
        r#"routes nav
  home "/"
  detail "/items/:id"
component App
  view
    text `${top(nav).id} ${performanceNow().toString()}` testId="t"
"#,
    )
    .unwrap();
    let mut host = Host::new(&plan);
    assert_eq!(host.apply(&Op::Open("/")), "Ok(\"/\")");
    assert_eq!(host.engine.live_clock(Box::new(|| 50.)), Verdict::Accepted);
    assert_eq!(host.apply(&Op::Open("/items/7")), "Ok(\"/items/7\")");
    let node = host.node("t");
    let texts = host.engine.sync(Question::Text { node });
    let Ok(Answered::Texts(texts)) = texts else {
        panic!("{texts:?}")
    };
    assert!(texts[0].ends_with(" 50"), "{texts:?}");
}

/// A publication the scroll selector refuses must not consume host node numbers.
#[cfg(exact_native)]
#[test]
fn a_refused_publication_leaves_the_host_numbers() {
    let plan = props_only(
        contract::compile(
            r#"component App
  state rows = ["a", "b"]
  state scroller = "first"
  action edit(v: string)
    rows = [v, "b"]
  action pick(v: string)
    scroller = v
  view
    view navigationBack="back"
      view navigationKey="1" navigationScroll=scroller
        view
          for row in rows key=row
            text row testId="row"
        text "edit" input=edit testId="edit"
        text "pick" input=pick testId="pick"
        scroll id="first" height=40
          text "one"
        scroll id="dup" height=40
          text "two"
        scroll id="dup" height=40
          text "three"
"#,
        )
        .unwrap(),
    );
    let typed = |name: &'static str, text: &str| Op::Type(name, text.into());
    let row = Row {
        name: "take, refused scroll selector after a keyed replace".into(),
        // From the third replacement on, a new row reuses a freed slot under a new generation.
        prefix: vec![
            Op::Open("/"),
            Op::Present,
            typed("edit", "c"),
            Op::Present,
            typed("edit", "d"),
            Op::Present,
            typed("pick", "dup"),
            typed("edit", "e"),
        ],
        failing: Op::Take,
        next: vec![typed("pick", "first"), typed("edit", "f"), Op::Present],
        publish: false,
    };
    let mut host = Host::new(&plan);
    for op in &row.prefix {
        host.apply(op);
    }
    let held = host.engine.numbers.clone();
    assert!(host.apply(&row.failing).starts_with("Err"));
    assert_eq!(host.engine.numbers, held, "a refused take numbers nothing");
    let outcome = difference(&plan, &row).unwrap();
    assert!(outcome.starts_with("Err"), "{outcome}");
    println!("equal after {}: {outcome}", row.name);
}

/// Keep only property bindings, apart from the platform appearance the compiler adds.
#[cfg(exact_native)]
fn props_only(mut plan: Plan) -> Plan {
    let mut bindings = Vec::new();
    for node in plan.nodes.to_mut() {
        let start = bindings.len() as u32;
        bindings.extend(
            node.bindings
                .iter()
                .map(|id| plan.bindings.get(id.0 as usize).unwrap())
                .filter(|b| b.kind == exact_plan::BindingKind::Prop),
        );
        node.bindings = exact_plan::BindingsRange {
            start,
            len: bindings.len() as u32 - start,
        };
    }
    *plan.bindings.to_mut() = bindings;
    Plan::decode(&plan.encode()).unwrap()
}
