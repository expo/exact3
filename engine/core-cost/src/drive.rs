//! One measured operation on either engine: the setup outside the brackets, the input,
//! its reply and each publication attempt inside them, as `engine/cost` brackets them.
use exact_engine_api::*;
use exact_engine_cost::{measured, Sample};
use exact_scene::Snapshot;
use serde_json::json;

pub fn phase<T>(s: &mut Sample, label: &str, f: impl FnOnce() -> T) -> T {
    let (v, c) = measured(f);
    s.phases.push((label.into(), c));
    v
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
}
impl<E> Default for Options<E> {
    fn default() -> Self {
        Self {
            layout: None,
            frames: true,
        }
    }
}
impl<E> Clone for Options<E> {
    fn clone(&self) -> Self {
        Self {
            layout: self.layout,
            frames: self.frames,
        }
    }
}

/// The bracket the host's application of each revision is read in. It is not the
/// engine's work, so [`total`] leaves it out on both engines.
pub const APPLICATION: &str = "apply";

/// Every publication attempt until an empty take, each take, application and
/// acknowledgement in its own bracket; the applied scene of each is kept for the comparison.
pub fn present<E: Engine>(e: &mut E, snapshot: &mut Snapshot, s: &mut Sample, o: &Options<E>) {
    for _ in 0..64 {
        if let Some(layout) = o.layout {
            phase(s, "layout", || layout(e));
        }
        let r = phase(s, "take", || e.take_revision().unwrap());
        let Some(r) = r else { return };
        s.bytes += r.size();
        s.changed += changed(&r);
        s.revisions += 1;
        phase(s, APPLICATION, || snapshot.apply(&r).unwrap());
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
        layout: None,
        frames: false,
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
        layout: None,
        frames: false,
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

/// The cheapest of the readings for each phase, in order.
pub fn minima(v: &[Sample]) -> Vec<(String, u64)> {
    let first = &v[0];
    first
        .phases
        .iter()
        .enumerate()
        .map(|(i, (name, _))| {
            let low = v.iter().map(|s| s.phases[i].1.instructions).min().unwrap();
            (name.clone(), low)
        })
        .collect()
}
/// The engine's work: every phase but the host's application.
pub fn total(v: &[(String, u64)]) -> u64 {
    v.iter().filter(|p| p.0 != APPLICATION).map(|p| p.1).sum()
}
/// The phases summed by kind: the input (each bracket that is not a publication
/// attempt), layout, take, the host's application and acknowledgement, each by name.
pub fn by_kind(v: &[(String, u64)]) -> serde_json::Value {
    let mut kinds = std::collections::BTreeMap::<&str, u64>::new();
    for (name, n) in v {
        let kind = match name.as_str() {
            "layout" => "layout",
            "take" | "layout+scene" => "take",
            "acknowledge" => "acknowledge",
            APPLICATION => "application",
            _ => "input",
        };
        *kinds.entry(kind).or_default() += n;
    }
    json!(kinds)
}
