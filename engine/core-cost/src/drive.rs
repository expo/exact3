//! One measured operation on either engine: the setup outside the brackets, the input,
//! its reply and each publication attempt inside them, as `engine/cost` brackets them.
use exact_engine_api::*;
use exact_engine_cost::{measured, Sample};
use exact_scene::Snapshot;
use serde_json::json;

/// One bracket of a reading. A host without the instruction counter still reads counted
/// work: its brackets carry no cost, and [`instructions`] refuses to read one.
pub fn phase<T>(s: &mut Sample, label: &str, f: impl FnOnce() -> T) -> T {
    let (v, c) = if COUNTER {
        measured(f)
    } else {
        (f(), exact_engine_cost::Cost::default())
    };
    s.phases.push((label.into(), c));
    v
}
/// Whether this host counts retired instructions.
const COUNTER: bool = cfg!(target_os = "macos");
/// A bracket's instructions, on a host that counted them.
pub fn instructions(c: &exact_engine_cost::Cost) -> u64 {
    assert!(
        COUNTER,
        "instruction measurements need macOS ri_instructions; run on a counter-capable host"
    );
    c.instructions
}
fn accepted(v: Verdict) {
    assert_eq!(v, Verdict::Accepted);
}
pub fn find<E: Engine>(e: &mut E, id: &str) -> u32 {
    match e.sync(Question::Find { test_id: id.into() }).unwrap() {
        Answered::Node(Some(n)) => n,
        v => panic!("missing {id}: {v:?}"),
    }
}
fn event<E: Engine>(e: &mut E, v: Event) {
    assert_eq!(e.post(v), Verdict::Queued);
    accepted(e.run());
    assert_eq!(e.run(), Verdict::Idle);
}
fn work<E: Engine>(e: &mut E, method: &str, suffix: &str) -> E::Capability {
    let mut w = e.take_work();
    assert_eq!(w.len(), 1, "expected one {method} {suffix}");
    let w = w.pop().unwrap();
    assert_eq!(w.method, method);
    assert!(w.url.ends_with(suffix), "{}", w.url);
    w.capability
}
fn response(body: &[u8]) -> Reply {
    Reply::Response {
        status: 200,
        headers: vec![],
        body: body.to_vec(),
    }
}

/// What a reading splits and keeps beyond the engine's own brackets.
pub struct Options<E> {
    /// A layout-only entry, run before each take in its own `layout` bracket, so that the
    /// take holds publication alone; `None` where the engine has none.
    pub layout: Option<fn(&mut E)>,
    /// Keep each applied frame for the comparison.
    pub frames: bool,
    /// Take once more before each acknowledgement, in its own [`BLOCKED`] bracket.
    pub blocked: bool,
}
impl<E> Default for Options<E> {
    fn default() -> Self {
        Self {
            layout: None,
            frames: true,
            blocked: false,
        }
    }
}
impl<E> Clone for Options<E> {
    fn clone(&self) -> Self {
        Self {
            layout: self.layout,
            frames: self.frames,
            blocked: self.blocked,
        }
    }
}

/// The bracket the host's application of each revision is read in. It is not the
/// engine's work, so [`total`] leaves it out on both engines.
pub const APPLICATION: &str = "apply";
/// The bracket a take before an acknowledgement is read in, which the driver adds to the
/// turn and [`total`] leaves out.
pub const BLOCKED: &str = exact_engine_cost::BLOCKED;

/// Every publication attempt until an empty take, each take, application and
/// acknowledgement in its own bracket and the nodes each attempt changes beside them; the
/// applied scene of each is kept for the comparison.
pub fn present<E: Engine>(e: &mut E, snapshot: &mut Snapshot, s: &mut Sample, o: &Options<E>) {
    for _ in 0..64 {
        if let Some(layout) = o.layout {
            phase(s, "layout", || layout(e));
        }
        let r = phase(s, "take", || e.take_revision().unwrap());
        s.publications.push(r.as_ref().map_or(0, changed));
        let Some(r) = r else { return };
        s.bytes += r.size();
        s.changed += s.publications.last().unwrap();
        s.revisions += 1;
        phase(s, APPLICATION, || snapshot.apply(&r).unwrap());
        if o.blocked {
            let again = phase(s, BLOCKED, || e.take_revision().unwrap());
            assert!(again.is_none(), "a take before its acknowledgement");
            s.publications.push(0);
        }
        let h = r.header;
        phase(s, "acknowledge", || {
            accepted(e.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)))
        });
        if o.frames {
            s.frames.push((snapshot.tables(), e.url()));
        }
    }
    panic!("publication never settles; bound the fill");
}
fn settle<E: Engine>(e: &mut E, snapshot: &mut Snapshot) {
    present(e, snapshot, &mut Sample::default(), &Options::default());
}

/// Node identities a revision affects, as `engine/cost` counts them: node records, rows of
/// tables keyed by node, and node removals.
pub fn changed(r: &exact_scene::Revision) -> usize {
    let mut ids: std::collections::BTreeSet<u32> = r.nodes.iter().map(|n| n.node).collect();
    struct Changed<'a>(
        &'a exact_scene::Revision,
        &'a mut std::collections::BTreeSet<u32>,
    );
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
    ids.extend(
        r.removals
            .iter()
            .filter(|x| x.table == node)
            .map(|x| x.key as u32),
    );
    ids.len()
}

/// The Rows fixture's operations at one size. Positions are row indices.
#[derive(Clone, Copy, Debug)]
pub enum Op {
    Boot,
    Press(usize),
    Equal,
    One(usize),
    All,
    Insert(usize),
    Remove(usize),
    Move,
    Scroll,
    /// A property of the rows' parent changes, on [`crate::parent_source`]'s plan.
    Parent,
}
impl Op {
    pub fn name(self, n: usize) -> String {
        let at = |i: usize| match i {
            0 => "head".to_string(),
            i if i + 1 >= n => "tail".into(),
            _ => "middle".into(),
        };
        match self {
            Op::Boot => "boot".into(),
            Op::Press(i) => format!("press-{}", at(i)),
            Op::Equal => "reply-equal".into(),
            Op::One(i) => format!("reply-one-{}", at(i)),
            Op::All => "reply-all".into(),
            Op::Insert(i) => format!("insert-{}", at(i)),
            Op::Remove(i) => format!("remove-{}", at(i)),
            Op::Move => "move-head-to-tail".into(),
            Op::Scroll => "scroll-one-row".into(),
            Op::Parent => "parent-property".into(),
        }
    }
    /// The matrix at `n` rows: first, middle and last where a position applies.
    pub fn matrix(n: usize) -> Vec<Op> {
        let at = [0, n / 2, n - 1];
        let mut v = vec![Op::Boot];
        v.extend(at.map(Op::Press));
        v.push(Op::Equal);
        v.extend(at.map(Op::One));
        v.push(Op::All);
        v.extend([0, n / 2, n].map(Op::Insert));
        v.extend(at.map(Op::Remove));
        v.push(Op::Move);
        v
    }
}

/// A list body with `n` rows after an operation; an equal body reverses field order.
pub fn body(n: usize, op: Op) -> Vec<u8> {
    let row = |id: usize, x: bool| json!({"id": id, "title": format!("Note {id}{}", if x {"x"} else {""})});
    let mut rows: Vec<_> = (1..=n).map(|id| row(id, matches!(op, Op::All))).collect();
    match op {
        Op::One(i) => rows[i] = row(i + 1, true),
        Op::Insert(i) => rows.insert(i, row(n + 1, false)),
        Op::Remove(i) => drop(rows.remove(i)),
        Op::Move => {
            let head = rows.remove(0);
            rows.push(head);
        }
        Op::Equal => {
            let text: Vec<_> = rows
                .iter()
                .map(|r| format!("{{\"title\":{},\"id\":{}}}", r["title"], r["id"]))
                .collect();
            return format!("[{}]", text.join(",")).into_bytes();
        }
        _ => {}
    }
    serde_json::to_vec(&rows).unwrap()
}

/// `engine/cost/fixtures/rows.contract`: rows addressed by position, with a queue.
pub fn rows_fixture() -> Vec<u8> {
    let src = include_str!("../../cost/fixtures/rows.contract");
    contract::compile(src).unwrap().encode()
}

/// One reading of `op` at `n` rows on a fresh engine; `observe` runs after setup and after
/// the measured operation, outside every bracket.
pub fn rows_op<E: Engine>(e: E, n: usize, op: Op, observe: impl FnMut(&E)) -> Sample {
    rows_op_with(e, n, op, observe, &Options::default())
}

/// [`rows_op`] with its options. The setup's last frame is kept first, so that the
/// comparison numbers identities from it; the scroll checks the offset it reached.
pub fn rows_op_with<E: Engine>(
    mut e: E,
    n: usize,
    op: Op,
    mut observe: impl FnMut(&E),
    o: &Options<E>,
) -> Sample {
    let mut snapshot = Snapshot::default();
    let mut s = Sample::default();
    let base = body(n, Op::Boot);
    if let Op::Boot = op {
        let reply = response(&base);
        observe(&e);
        phase(&mut s, "open+list-reply", || {
            e.open("/").unwrap();
            let c = work(&mut e, "GET", "/notes");
            accepted(e.deliver(&c, reply));
        });
        present(&mut e, &mut snapshot, &mut s, o);
        observe(&e);
        return finish(e, snapshot, s);
    }
    e.open("/").unwrap();
    let c = work(&mut e, "GET", "/notes");
    accepted(e.deliver(&c, response(&base)));
    settle(&mut e, &mut snapshot);
    match op {
        Op::Press(i) => {
            // The E18 plan names a row by its id, one more than its index.
            let node = find(&mut e, &format!("row-{}", i + 1));
            keep_setup(&e, &snapshot, &mut s, o);
            observe(&e);
            phase(&mut s, "press", || event(&mut e, Event::Press { node }));
        }
        Op::Parent => {
            let node = find(&mut e, "relabel");
            keep_setup(&e, &snapshot, &mut s, o);
            observe(&e);
            phase(&mut s, "press", || event(&mut e, Event::Press { node }));
        }
        Op::Scroll => {
            let node = find(&mut e, "window");
            let from = e.turns(0).len() as u64;
            keep_setup(&e, &snapshot, &mut s, o);
            observe(&e);
            phase(&mut s, "scroll", || {
                let motion = ScrollMotion::By(32.);
                let position = None;
                event(
                    &mut e,
                    Event::Scroll {
                        node,
                        motion,
                        position,
                    },
                )
            });
            assert_eq!(
                scrolled(&e, from),
                Some(32.),
                "the offset the scroll reached"
            );
        }
        _ => {
            let node = find(&mut e, "refresh");
            event(&mut e, Event::Press { node });
            let c = work(&mut e, "PATCH", "/refresh");
            accepted(e.deliver(&c, response(br#"{"id":1,"title":"Note 1"}"#)));
            let c = work(&mut e, "GET", "/notes");
            settle(&mut e, &mut snapshot);
            let reply = response(&body(n, op));
            s.body_bytes = body(n, op).len();
            keep_setup(&e, &snapshot, &mut s, o);
            observe(&e);
            phase(&mut s, "list-reply", || accepted(e.deliver(&c, reply)));
        }
    }
    present(&mut e, &mut snapshot, &mut s, o);
    observe(&e);
    finish(e, snapshot, s)
}

/// One reading of a virtualized Rows one-row window exchange at `n` rows (`n >= 100`):
/// settles the 96 px port at the middle of the list (`(n / 2) * 24` px), then brackets a
/// single 24 px scroll step that mounts one row and retires one row.
pub fn window_exchange_op<E: Engine>(mut e: E, n: usize, o: &Options<E>) -> Sample {
    let mut snapshot = Snapshot::default();
    let mut s = Sample::default();
    let base = body(n, Op::Boot);
    e.open("/").unwrap();
    let c = work(&mut e, "GET", "/notes");
    accepted(e.deliver(&c, response(&base)));
    settle(&mut e, &mut snapshot);
    let node = find(&mut e, "window");
    let middle = (n / 2) as f64 * 24.;
    event(
        &mut e,
        Event::Scroll {
            node,
            motion: ScrollMotion::By(middle),
            position: None,
        },
    );
    settle(&mut e, &mut snapshot);
    let from = e.turns(0).len() as u64;
    keep_setup(&e, &snapshot, &mut s, o);
    phase(&mut s, "window-exchange", || {
        event(
            &mut e,
            Event::Scroll {
                node,
                motion: ScrollMotion::By(24.),
                position: None,
            },
        )
    });
    assert_eq!(
        scrolled(&e, from),
        Some(middle + 24.),
        "the offset the virtualized exchange reached"
    );
    present(&mut e, &mut snapshot, &mut s, o);
    finish(e, snapshot, s)
}

fn keep_setup<E: Engine>(e: &E, snapshot: &Snapshot, s: &mut Sample, o: &Options<E>) {
    if o.frames {
        s.frames.push((snapshot.tables(), e.url()));
    }
}

/// The offset the turn record gives the last scroll since turn `from`.
pub fn scrolled<E: Engine>(e: &E, from: u64) -> Option<f64> {
    e.turns(from).iter().rev().find_map(|t| match &t.cause {
        Cause::Event(Event::Scroll {
            position: Some(p), ..
        }) => Some(p.offset),
        _ => None,
    })
}

/// Repeats `op` on one booted engine `times` times or until `seconds` pass, so a sampling
/// profiler sees the operation and not the boot: a press presses the head row again, and
/// a reply alternates its body with the base body. Nothing is kept for a comparison.
pub fn repeat<E: Engine>(mut e: E, n: usize, op: Op, times: usize, seconds: u64) -> usize {
    let mut snapshot = Snapshot::default();
    let mut s = Sample::default();
    // Nothing kept for a comparison runs in the held loop.
    let quiet = Options {
        frames: false,
        ..Options::default()
    };
    e.open("/").unwrap();
    let c = work(&mut e, "GET", "/notes");
    accepted(e.deliver(&c, response(&body(n, Op::Boot))));
    present(&mut e, &mut snapshot, &mut s, &quiet);
    let start = std::time::Instant::now();
    let mut done = 0;
    while done < times && start.elapsed().as_secs() < seconds {
        if let Op::Press(i) = op {
            let node = find(&mut e, &format!("row-{}", i + 1));
            event(&mut e, Event::Press { node });
        } else {
            let node = find(&mut e, "refresh");
            event(&mut e, Event::Press { node });
            let c = work(&mut e, "PATCH", "/refresh");
            accepted(e.deliver(&c, response(br#"{"id":1,"title":"Note 1"}"#)));
            let c = work(&mut e, "GET", "/notes");
            present(&mut e, &mut snapshot, &mut s, &quiet);
            let next = if done % 2 == 0 { op } else { Op::Boot };
            accepted(e.deliver(&c, response(&body(n, next))));
        }
        present(&mut e, &mut snapshot, &mut s, &quiet);
        s.phases.clear();
        s.frames.clear();
        done += 1;
    }
    done
}

/// Types into Notes' title field on one booted engine with `n` notes listed and the first
/// open, `times` times or until `seconds` pass, alternating two texts.
pub fn type_repeatedly<E: Engine>(mut e: E, n: usize, times: usize, seconds: u64) -> usize {
    let mut snapshot = Snapshot::default();
    let mut s = Sample::default();
    // Nothing kept for a comparison runs in the held loop.
    let quiet = Options {
        frames: false,
        ..Options::default()
    };
    e.open("/").unwrap();
    let c = work(&mut e, "GET", "/notes");
    accepted(e.deliver(&c, response(&body(n, Op::Boot))));
    present(&mut e, &mut snapshot, &mut s, &quiet);
    let node = find(&mut e, "row-1");
    event(&mut e, Event::Press { node });
    let c = work(&mut e, "GET", "/notes/1");
    accepted(e.deliver(&c, response(br#"{"id":1,"title":"Note 1"}"#)));
    present(&mut e, &mut snapshot, &mut s, &quiet);
    let node = find(&mut e, "title");
    let start = std::time::Instant::now();
    let mut done = 0;
    while done < times && start.elapsed().as_secs() < seconds {
        let text = if done % 2 == 0 { "Note 1x" } else { "Note 1" };
        event(
            &mut e,
            Event::Text {
                node,
                text: text.into(),
            },
        );
        present(&mut e, &mut snapshot, &mut s, &quiet);
        s.phases.clear();
        s.frames.clear();
        done += 1;
    }
    done
}

/// Notes' phases on one engine with `n` notes, the host applying every revision and
/// keeping nothing else: the cold open, the list's reply, the press to the first note with
/// its reply, a typed character and Back. `mark` runs after each phase's publication.
pub fn notes_phases<E: Engine>(mut e: E, n: usize, mut mark: impl FnMut(&str, &E)) {
    let mut snapshot = Snapshot::default();
    // Unmeasured: a heap reading needs no instruction counter, which only macOS has.
    let mut settle = |e: &mut E| {
        while let Some(r) = e.take_revision().unwrap() {
            snapshot.apply(&r).unwrap();
            let h = r.header;
            accepted(e.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)));
        }
    };
    e.open("/").unwrap();
    let c = work(&mut e, "GET", "/notes");
    settle(&mut e);
    mark("open", &e);
    accepted(e.deliver(&c, response(&body(n, Op::Boot))));
    settle(&mut e);
    mark("list-reply", &e);
    let node = find(&mut e, "row-1");
    event(&mut e, Event::Press { node });
    let c = work(&mut e, "GET", "/notes/1");
    accepted(e.deliver(&c, response(br#"{"id":1,"title":"Note 1"}"#)));
    settle(&mut e);
    mark("press", &e);
    let node = find(&mut e, "title");
    let text = "Note 1x".into();
    event(&mut e, Event::Text { node, text });
    settle(&mut e);
    mark("type", &e);
    event(&mut e, Event::Back);
    settle(&mut e);
    mark("back", &e);
}

fn finish<E: Engine>(e: E, snapshot: Snapshot, mut s: Sample) -> Sample {
    s.texts = snapshot
        .tables()
        .sides
        .texts
        .values()
        .map(|(_, t)| t.clone())
        .collect();
    s.url = e.url();
    s
}

/// Two subjects' readings in the comparison's classes, the current engine's as the
/// reference: the worst class over every kept frame, and differing for any difference in
/// the frame count, the texts or the URL.
pub fn agree(reference: &Sample, core: &Sample) -> Result<crate::classes::Class, String> {
    use crate::classes::{Class, Frames};
    let (a, b) = (reference, core);
    if a.frames.len() != b.frames.len() {
        return Err(format!("{} and {} frames", a.frames.len(), b.frames.len()));
    }
    let mut frames = Frames::default();
    let mut worst = Class::Equal;
    for (i, (x, y)) in a.frames.iter().zip(&b.frames).enumerate() {
        if x.1 != y.1 {
            return Err(format!("frame {i}: URL {} and {}", x.1, y.1));
        }
        match frames.compare(&x.0, &y.0) {
            (Class::Differs, why) => return Err(format!("frame {i}: {why}")),
            (class, _) => worst = worst.max(class),
        }
    }
    let sorted = |s: &Sample| {
        let mut t = s.texts.clone();
        t.sort();
        t
    };
    if sorted(a) != sorted(b) || a.url != b.url {
        return Err("texts or URL differ".into());
    }
    Ok(worst)
}

/// The phases of the reading whose total is lowest: one complete turn, as it ran.
pub fn cheapest(v: &[Sample]) -> Vec<(String, u64)> {
    let phases = |s: &Sample| -> Vec<(String, u64)> {
        s.phases
            .iter()
            .map(|(n, c)| (n.clone(), instructions(c)))
            .collect()
    };
    v.iter()
        .map(phases)
        .min_by_key(|p| total(p))
        .expect("at least one reading")
}
/// The engine's work: every phase but the host's application and the blocked takes.
pub fn total(v: &[(String, u64)]) -> u64 {
    (v.iter())
        .filter(|p| p.0 != APPLICATION && p.0 != BLOCKED)
        .map(|p| p.1)
        .sum()
}
/// The phases summed by kind: the input (each bracket that is not a publication
/// attempt), layout, take, blocked take, the host's application and acknowledgement, each
/// by name.
pub fn by_kind(v: &[(String, u64)]) -> serde_json::Value {
    let mut kinds = std::collections::BTreeMap::<&str, u64>::new();
    for (name, n) in v {
        let kind = match name.as_str() {
            "layout" => "layout",
            "take" | "layout+scene" => "take",
            "acknowledge" => "acknowledge",
            BLOCKED => "blocked",
            APPLICATION => "application",
            _ => "input",
        };
        *kinds.entry(kind).or_default() += n;
    }
    json!(kinds)
}

/// A Notes turn [`notes_turn`] counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotesStep {
    /// A press on the first row, which pushes the detail.
    Press,
    /// One typed character in the open note's title field.
    Type,
    /// Back from the open note to the list.
    Back,
}

/// One Notes turn with `n` notes listed, on a fresh engine: the press to the first note's
/// detail, or, with the first note open, a typed character or Back. `observe` runs before
/// the turn and after its publication, outside every bracket.
pub fn notes_turn<E: Engine>(
    mut e: E,
    n: usize,
    step: NotesStep,
    mut observe: impl FnMut(&E),
) -> Sample {
    let mut snapshot = Snapshot::default();
    let mut s = Sample::default();
    let quiet = |e: &mut E, snapshot: &mut Snapshot| {
        present(e, snapshot, &mut Sample::default(), &Options::default())
    };
    e.open("/").unwrap();
    let c = work(&mut e, "GET", "/notes");
    accepted(e.deliver(&c, response(&body(n, Op::Boot))));
    quiet(&mut e, &mut snapshot);
    let node = find(&mut e, "row-1");
    if step == NotesStep::Press {
        observe(&e);
        phase(&mut s, "press", || event(&mut e, Event::Press { node }));
    } else {
        event(&mut e, Event::Press { node });
        let c = work(&mut e, "GET", "/notes/1");
        accepted(e.deliver(&c, response(br#"{"id":1,"title":"Note 1"}"#)));
        quiet(&mut e, &mut snapshot);
        let node = find(&mut e, "title");
        observe(&e);
        if step == NotesStep::Type {
            phase(&mut s, "type", || {
                let text = "Note 1x".into();
                event(&mut e, Event::Text { node, text })
            });
        } else {
            phase(&mut s, "back", || event(&mut e, Event::Back));
        }
    }
    present(&mut e, &mut snapshot, &mut s, &Options::default());
    observe(&e);
    finish(e, snapshot, s)
}

/// A reply changing one row of Notes' list, after a save with the first note open and a
/// return to the list, on a fresh engine with `n` notes; `observe` runs before the reply
/// and after its publication, outside every bracket.
pub fn notes_reply<E: Engine>(mut e: E, n: usize, mut observe: impl FnMut(&E)) -> Sample {
    let mut snapshot = Snapshot::default();
    let mut s = Sample::default();
    e.open("/").unwrap();
    let c = work(&mut e, "GET", "/notes");
    accepted(e.deliver(&c, response(&body(n, Op::Boot))));
    present(
        &mut e,
        &mut snapshot,
        &mut Sample::default(),
        &Options::default(),
    );
    let node = find(&mut e, "row-1");
    event(&mut e, Event::Press { node });
    let c = work(&mut e, "GET", "/notes/1");
    accepted(e.deliver(&c, response(br#"{"id":1,"title":"Note 1"}"#)));
    present(
        &mut e,
        &mut snapshot,
        &mut Sample::default(),
        &Options::default(),
    );
    let node = find(&mut e, "save");
    event(&mut e, Event::Press { node });
    let c = work(&mut e, "PATCH", "/notes/1");
    accepted(e.deliver(&c, response(br#"{"id":1,"title":"Note 1"}"#)));
    let c = work(&mut e, "GET", "/notes");
    event(&mut e, Event::Back);
    present(
        &mut e,
        &mut snapshot,
        &mut Sample::default(),
        &Options::default(),
    );
    let reply = response(&body(n, Op::One(0)));
    observe(&e);
    phase(&mut s, "list-reply", || accepted(e.deliver(&c, reply)));
    present(&mut e, &mut snapshot, &mut s, &Options::default());
    observe(&e);
    finish(e, snapshot, s)
}

/// A turn taken many times in a row on one engine, each as a shown input, so that its
/// acceptance reads the shown snapshot and pays for what earlier publications deferred.
#[derive(Clone, Copy, Debug)]
pub enum Consecutive {
    /// A shown press on the row at this index.
    Press(usize),
    /// A shown character typed into Notes' title field, the first note open.
    Type,
    /// A reply changing the row at this index, alternating with the base body, each with
    /// the shown press on `refresh` that follows it.
    Reply(usize),
}
impl Consecutive {
    pub fn name(self, n: usize) -> String {
        match self {
            Consecutive::Press(i) => Op::Press(i).name(n),
            Consecutive::Type => "notes-type".into(),
            Consecutive::Reply(i) => Op::One(i).name(n),
        }
    }
}

/// A shown input on `node` as the host's snapshot holds it.
fn shown(snapshot: &Snapshot, node: u32, input: Event) -> Event {
    let generation = snapshot.item(node).map_or(0, |i| i.node.generation);
    Event::Shown {
        revision: snapshot.header.revision,
        generation,
        input: Box::new(input),
    }
}

/// The engine's work in each of `times` consecutive turns after one setup on a fresh
/// engine: the shown input, every publication attempt until an empty take and each
/// acknowledgement, the host's application left out.
pub fn consecutive<E: Engine>(mut e: E, n: usize, kind: Consecutive, times: usize) -> Vec<u64> {
    let mut snapshot = Snapshot::default();
    let quiet = Options {
        frames: false,
        ..Options::default()
    };
    let work_of = |s: &Sample| {
        let phases: Vec<_> = s
            .phases
            .iter()
            .map(|(n, c)| (n.clone(), instructions(c)))
            .collect();
        total(&phases)
    };
    e.open("/").unwrap();
    let c = work(&mut e, "GET", "/notes");
    accepted(e.deliver(&c, response(&body(n, Op::Boot))));
    settle(&mut e, &mut snapshot);
    let mut out = Vec::with_capacity(times);
    match kind {
        Consecutive::Press(i) => {
            let node = find(&mut e, &format!("row-{}", i + 1));
            for _ in 0..times {
                let mut s = Sample::default();
                let input = shown(&snapshot, node, Event::Press { node });
                phase(&mut s, "press", || event(&mut e, input));
                present(&mut e, &mut snapshot, &mut s, &quiet);
                out.push(work_of(&s));
            }
        }
        Consecutive::Type => {
            let node = find(&mut e, "row-1");
            event(&mut e, Event::Press { node });
            let c = work(&mut e, "GET", "/notes/1");
            accepted(e.deliver(&c, response(br#"{"id":1,"title":"Note 1"}"#)));
            settle(&mut e, &mut snapshot);
            let node = find(&mut e, "title");
            for k in 0..times {
                let mut s = Sample::default();
                let text = if k % 2 == 0 { "Note 1x" } else { "Note 1" };
                let input = shown(
                    &snapshot,
                    node,
                    Event::Text {
                        node,
                        text: text.into(),
                    },
                );
                phase(&mut s, "type", || event(&mut e, input));
                present(&mut e, &mut snapshot, &mut s, &quiet);
                out.push(work_of(&s));
            }
        }
        Consecutive::Reply(i) => {
            let refresh = find(&mut e, "refresh");
            let mut pending: Option<Sample> = None;
            for k in 0..=times {
                // The shown press that follows a reply reads what its publication deferred.
                let mut s = Sample::default();
                let input = shown(&snapshot, refresh, Event::Press { node: refresh });
                phase(&mut s, "shown", || event(&mut e, input));
                if let Some(mut reply) = pending.take() {
                    reply.phases.extend(s.phases.drain(..));
                    out.push(work_of(&reply));
                }
                if k == times {
                    break;
                }
                let c = work(&mut e, "PATCH", "/refresh");
                accepted(e.deliver(&c, response(br#"{"id":1,"title":"Note 1"}"#)));
                let c = work(&mut e, "GET", "/notes");
                settle(&mut e, &mut snapshot);
                let op = if k % 2 == 0 { Op::One(i) } else { Op::Boot };
                let reply = response(&body(n, op));
                let mut r = Sample::default();
                phase(&mut r, "list-reply", || accepted(e.deliver(&c, reply)));
                present(&mut e, &mut snapshot, &mut r, &quiet);
                pending = Some(r);
            }
        }
    }
    out
}

/// One of Notes' turns, taken many times in a row on one engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotesTurn {
    /// Opening the list on a fresh engine and its reply; each turn constructs its engine
    /// outside every bracket.
    Open,
    /// The refreshed list's reply after a save, changing the first note and then not.
    ListReply,
    /// The refreshed list's reply after a save, equal to the list shown.
    EqualReply,
    /// A shown press on the first row and the detail's reply.
    Detail,
    /// A shown character typed into the open note's title.
    Type,
    /// Back from the open note to the list.
    Back,
    /// A shown press on save, the mutation's reply and the refreshed list's.
    Save,
}
impl NotesTurn {
    pub const ALL: [NotesTurn; 7] = [
        NotesTurn::Open,
        NotesTurn::ListReply,
        NotesTurn::EqualReply,
        NotesTurn::Detail,
        NotesTurn::Type,
        NotesTurn::Back,
        NotesTurn::Save,
    ];
    pub fn name(self) -> &'static str {
        match self {
            NotesTurn::Open => "open",
            NotesTurn::ListReply => "list-reply",
            NotesTurn::EqualReply => "equal-reply",
            NotesTurn::Detail => "press-to-detail",
            NotesTurn::Type => "type",
            NotesTurn::Back => "back",
            NotesTurn::Save => "save-and-refresh",
        }
    }
}

/// A shown text input on the button `id`, measured into `s`: both engines accept it
/// against the shown snapshot, so it reads what earlier publications deferred, and refuse
/// it at commit, so it changes nothing.
fn read_shown<E: Engine>(e: &mut E, snapshot: &Snapshot, id: &str, s: &mut Sample) {
    let node = find(e, id);
    let input = shown(
        snapshot,
        node,
        Event::Text {
            node,
            text: "x".into(),
        },
    );
    let (posted, ran) = phase(s, "shown-read", || (e.post(input), e.run()));
    assert_eq!((posted, ran), (Verdict::Queued, Verdict::CommitRefused));
}

/// The engine's work in each of `times` consecutive Notes turns after one setup on a
/// fresh engine from `make` with `n` notes: the turn, every publication attempt until an
/// empty take, each acknowledgement and the shown read that follows, the host's
/// application left out, with the bytes of the bodies the turn decodes. What returns to
/// the turn's starting page between turns is not measured. A turn `keep` names also keeps
/// its frames, taken outside every bracket.
pub fn notes_consecutive<E: Engine>(
    mut make: impl FnMut() -> E,
    n: usize,
    turn: NotesTurn,
    times: usize,
    keep: impl Fn(usize) -> bool,
) -> Vec<Sample> {
    let mut snapshot = Snapshot::default();
    let one = |title: &str| format!(r#"{{"id":1,"title":"{title}"}}"#).into_bytes();
    let list = |changed: bool| crate::notes::list(n, changed);
    let mut out = Vec::with_capacity(times);
    if turn == NotesTurn::Open {
        for k in 0..times {
            let quiet = Options {
                frames: keep(k),
                ..Options::default()
            };
            let mut e = make();
            let mut snapshot = Snapshot::default();
            let mut s = Sample::default();
            let reply = response(&list(false));
            s.body_bytes = list(false).len();
            phase(&mut s, "open+list-reply", || {
                e.open("/").unwrap();
                let c = work(&mut e, "GET", "/notes");
                accepted(e.deliver(&c, reply));
            });
            present(&mut e, &mut snapshot, &mut s, &quiet);
            read_shown(&mut e, &snapshot, "row-1", &mut s);
            out.push(s);
        }
        return out;
    }
    let mut e = make();
    e.open("/").unwrap();
    let c = work(&mut e, "GET", "/notes");
    accepted(e.deliver(&c, response(&list(false))));
    settle(&mut e, &mut snapshot);
    let open = |e: &mut E, snapshot: &mut Snapshot| {
        let node = find(e, "row-1");
        event(e, Event::Press { node });
        let c = work(e, "GET", "/notes/1");
        accepted(e.deliver(&c, response(&one("Note 1"))));
        settle(e, snapshot);
    };
    if matches!(turn, NotesTurn::Type | NotesTurn::Save) {
        open(&mut e, &mut snapshot);
    }
    for k in 0..times {
        let quiet = Options {
            frames: keep(k),
            ..Options::default()
        };
        let mut s = Sample::default();
        let text = if k % 2 == 0 { "Note 1x" } else { "Note 1" };
        match turn {
            NotesTurn::Open => unreachable!(),
            NotesTurn::Detail => {
                let node = find(&mut e, "row-1");
                let input = shown(&snapshot, node, Event::Press { node });
                let c = phase(&mut s, "press", || {
                    event(&mut e, input);
                    work(&mut e, "GET", "/notes/1")
                });
                present(&mut e, &mut snapshot, &mut s, &quiet);
                let reply = response(&one("Note 1"));
                s.body_bytes = one("Note 1").len();
                phase(&mut s, "detail-reply", || accepted(e.deliver(&c, reply)));
                present(&mut e, &mut snapshot, &mut s, &quiet);
                read_shown(&mut e, &snapshot, "save", &mut s);
                out.push(s);
                event(&mut e, Event::Back);
                settle(&mut e, &mut snapshot);
            }
            NotesTurn::Back => {
                open(&mut e, &mut snapshot);
                phase(&mut s, "back", || event(&mut e, Event::Back));
                present(&mut e, &mut snapshot, &mut s, &quiet);
                read_shown(&mut e, &snapshot, "row-1", &mut s);
                out.push(s);
            }
            NotesTurn::Type => {
                let node = find(&mut e, "title");
                let input = Event::Text {
                    node,
                    text: text.into(),
                };
                let input = shown(&snapshot, node, input);
                phase(&mut s, "type", || event(&mut e, input));
                present(&mut e, &mut snapshot, &mut s, &quiet);
                read_shown(&mut e, &snapshot, "save", &mut s);
                out.push(s);
            }
            NotesTurn::ListReply | NotesTurn::EqualReply => {
                open(&mut e, &mut snapshot);
                let node = find(&mut e, "save");
                event(&mut e, Event::Press { node });
                let c = work(&mut e, "PATCH", "/notes/1");
                accepted(e.deliver(&c, response(&one("Note 1"))));
                let c = work(&mut e, "GET", "/notes");
                event(&mut e, Event::Back);
                settle(&mut e, &mut snapshot);
                let body = list(turn == NotesTurn::ListReply && k % 2 == 0);
                s.body_bytes = body.len();
                let reply = response(&body);
                phase(&mut s, "list-reply", || accepted(e.deliver(&c, reply)));
                present(&mut e, &mut snapshot, &mut s, &quiet);
                read_shown(&mut e, &snapshot, "row-1", &mut s);
                out.push(s);
            }
            NotesTurn::Save => {
                let node = find(&mut e, "title");
                event(
                    &mut e,
                    Event::Text {
                        node,
                        text: text.into(),
                    },
                );
                settle(&mut e, &mut snapshot);
                let node = find(&mut e, "save");
                let input = shown(&snapshot, node, Event::Press { node });
                let c = phase(&mut s, "send", || {
                    event(&mut e, input);
                    work(&mut e, "PATCH", "/notes/1")
                });
                present(&mut e, &mut snapshot, &mut s, &quiet);
                let reply = response(&one(text));
                let c = phase(&mut s, "mutation-reply", || {
                    accepted(e.deliver(&c, reply));
                    work(&mut e, "GET", "/notes")
                });
                present(&mut e, &mut snapshot, &mut s, &quiet);
                let body = list(k % 2 == 0);
                s.body_bytes = one(text).len() + body.len();
                let reply = response(&body);
                phase(&mut s, "refresh-reply", || accepted(e.deliver(&c, reply)));
                present(&mut e, &mut snapshot, &mut s, &quiet);
                read_shown(&mut e, &snapshot, "save", &mut s);
                out.push(s);
            }
        }
    }
    out
}
