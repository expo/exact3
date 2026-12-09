//! Component-owned requests (LLP 1172.013 E9, LLP 1191 S4b): each use of a
//! component that declares a `resource` or a `mutation` owns its own row,
//! so two instances never share a request, an answer or a send. An instance
//! under an `if` that hides is unmounted: its request is let go, an
//! upload's too, its late reply lands nowhere, and an instance mounted
//! again shows nothing of the old one's answer and asks afresh.
//!
//! [`explore`] is the check. A seed is either the same app written the way
//! a defective lowering would leave it (one root row shared by both
//! instances, a row no hiding lets go) or the compiled plan with the
//! lowering's work undone (no entry for what mounts the instance, every
//! instance gated on one arm), run through the same check.
use exact_kernel::{Kernel, PropId};
use exact_plan::{Plan, Value};
use exact_runner::{
    Answer, DataError, DataSource, Event, InFlight, Message, Outcome, Request, Response, Runner,
    Store,
};
use std::cell::RefCell;
use std::rc::Rc;

/// Two instances of `Card`, each under its own `if`.
const OWNED: &str = r##"shape Got
  phase: string
component App
  state showA = true
  state showB = true
  action toggleA
    showA = not showA
  action toggleB
    showB = not showB
  view
    column
      if showA
        Card(id="a")
      if showB
        Card(id="b")
component Card
  props
    id: string
  resource got = receive(id) as shape Got
  view
    column
      text `${id}:${got.phase}` testId=id
      text `${pending(got)}` testId=`pending-${id}`
"##;

/// Seed: the lowering gives both instances the one root row.
const ALIASED: &str = r##"shape Got
  phase: string
component App
  state showA = true
  state showB = true
  action toggleA
    showA = not showA
  action toggleB
    showB = not showB
  resource got = receive("a") as shape Got
  view
    column
      if showA
        Card(id="a", got=got)
      if showB
        Card(id="b", got=got)
component Card
  props
    id: string
    got: Got
  view
    text `${id}:${got.phase}` testId=id
"##;

/// Seed: each instance has its own row, but hiding it lets nothing go.
const UNCANCELLED: &str = r##"shape Got
  phase: string
component App
  state showA = true
  state showB = true
  action toggleA
    showA = not showA
  action toggleB
    showB = not showB
  resource gotA = receive("a") as shape Got
  resource gotB = receive("b") as shape Got
  view
    column
      if showA
        Card(id="a", got=gotA)
      if showB
        Card(id="b", got=gotB)
component Card
  props
    id: string
    got: Got
  view
    text `${id}:${got.phase}` testId=id
"##;

/// `receive(u)` waits for a GET of `https://example.test/<u>`, whose body is
/// the phase; `send(u)` is an upload there that tells its bytes sent. What
/// the runner let go is heard as the requests still in flight.
#[derive(Default, Clone)]
pub(super) struct Receiver {
    pub(super) in_flight: Rc<RefCell<Vec<String>>>,
}

/// An argument as a URL tail: a value that is no string (a state read
/// before it starts) is written out, so a check sees it.
fn tail(v: &Value) -> String {
    v.as_str().map_or_else(|| format!("{v:?}"), str::to_string)
}

impl DataSource for Receiver {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }

    fn answer(&mut self, _: &mut Store, source: &str, args: &[Value]) -> Result<Answer, DataError> {
        let url = format!("https://example.test/{}", tail(&args[0]));
        match source {
            "receive" => Ok(Answer::Later(Request::get(&url))),
            "send" => {
                let mut r = Request::get(&url).upload_progress();
                r.method = "POST".into();
                Ok(Answer::stream(r))
            }
            _ => Err(DataError::UnknownSource(source.into())),
        }
    }

    fn parse(
        &mut self,
        _: &mut Store,
        _: &str,
        _: &[Value],
        outcome: Outcome,
    ) -> Result<Answer, DataError> {
        let phase = match outcome {
            Outcome::Response(r) => String::from_utf8(r.body).unwrap(),
            Outcome::Message(m) => match m.sent() {
                Some((loaded, total)) => format!("{loaded}/{total}"),
                None => return Err(DataError::Unavailable("no progress".into())),
            },
            _ => return Err(DataError::Unavailable("no reply".into())),
        };
        Ok(Answer::Now(Value::record(vec![Value::str(&phase)])))
    }

    fn forgotten(&mut self, _: &Store, in_flight: &[InFlight<'_>]) {
        *self.in_flight.borrow_mut() = (in_flight.iter()).map(|f| tail(&f.args[0])).collect();
    }
}

pub(super) fn reply(body: &str) -> Outcome {
    Outcome::Response(Response {
        status: 200,
        headers: Vec::new(),
        body: body.as_bytes().to_vec(),
    })
}

/// The tickets the host was handed since the last call, by URL tail.
pub(super) fn asked<D: DataSource>(r: &mut Runner<D>) -> Vec<(String, u64)> {
    (r.take_requests().iter())
        .map(|o| {
            let tail = o.request.url.rsplit('/').next().unwrap();
            (tail.to_string(), o.ticket)
        })
        .collect()
}

/// The text the node `id` shows, or `None` when it is not mounted.
pub(super) fn shown<D: DataSource>(r: &Runner<D>, id: &str) -> Option<String> {
    let key = r.kernel().find_first_by_test_id(id)?;
    let node = r.kernel().node_by_key(key).unwrap();
    Some(node.props.str(PropId::Text).unwrap().into())
}

pub(super) fn boot(plan: Plan, source: Receiver) -> Runner<Receiver> {
    let viewport = Default::default();
    Runner::boot(plan, source, Kernel::with_monospace(), viewport, "/").unwrap()
}

/// Deliver `outcome` for `ticket`, which an unmounted instance asked: the
/// runner no longer holds it, drops it with its journal line and commits
/// nothing. What it did instead, if it did otherwise.
pub(super) fn refused_as_stale<D: DataSource>(
    r: &mut Runner<D>,
    ticket: u64,
    outcome: Outcome,
) -> Option<String> {
    if r.holds(ticket) {
        return Some(format!("ticket {ticket} is still held"));
    }
    match r.fulfill(ticket, outcome) {
        Ok(None) => {}
        other => return Some(format!("ticket {ticket} answered {other:?}")),
    }
    let want = format!("reply {ticket} dropped: no such request in flight");
    let last = r.journal().last().unwrap_or_default().to_string();
    (!last.contains(&want)).then(|| format!("journal: {last:?}, want {want:?}"))
}

/// The explorer: two mounted instances, one reply delivered to each, one
/// unmounted mid-flight and its late reply delivered while the other lives
/// and again once it is mounted again. Every failure it finds, in order.
fn explore(plan: Plan) -> Vec<String> {
    let mut found = Vec::new();
    let mut expect = |what: &str, got: Option<String>, want: Option<&str>| {
        if got.as_deref() != want {
            found.push(format!("{what}: {got:?}, want {want:?}"));
        }
    };
    let rows = plan.resources.len();
    expect("one row per instance", Some(rows.to_string()), Some("2"));
    let receiver = Receiver::default();
    let in_flight = receiver.in_flight.clone();
    let mut r = boot(plan, receiver);
    let first = asked(&mut r);
    let ticket = |tickets: &[(String, u64)], u: &str| {
        (tickets.iter().find(|t| t.0 == u)).map_or(u64::MAX, |t| t.1)
    };
    // a's reply lands on a alone (one row for both would show it on b).
    let _ = r.fulfill(ticket(&first, "a"), reply("a1"));
    expect("a's reply on a", shown(&r, "a"), Some("a:a1"));
    expect("a's reply on b", shown(&r, "b"), Some("b:"));
    let names: Vec<&str> = first.iter().map(|t| t.0.as_str()).collect();
    if names != ["a", "b"] {
        found.push(format!("mount asks once per instance: {names:?}"));
        return found;
    }
    // b's lands on b alone.
    r.fulfill(ticket(&first, "b"), reply("b1")).unwrap();
    expect("b's reply on a", shown(&r, "a"), Some("a:a1"));
    expect("b's reply on b", shown(&r, "b"), Some("b:b1"));

    // b unmounted and mounted again: the new instance shows nothing of the
    // old one's answer while it asks afresh.
    r.act("toggleB", Vec::new()).unwrap();
    r.act("toggleB", Vec::new()).unwrap();
    let again = asked(&mut r);
    let names: Vec<&str> = again.iter().map(|t| t.0.as_str()).collect();
    expect(
        "b remounted asks again",
        Some(format!("{names:?}")),
        Some("[\"b\"]"),
    );
    expect(
        "b remounted shows the old answer",
        shown(&r, "b"),
        Some("b:"),
    );
    expect(
        "b remounted is pending",
        shown(&r, "pending-b"),
        Some("true"),
    );

    // a is asked afresh, then unmounted with that request in flight: only
    // a's is let go, and its late reply lands nowhere.
    r.act("toggleA", Vec::new()).unwrap();
    r.act("toggleA", Vec::new()).unwrap();
    let a2 = ticket(&asked(&mut r), "a");
    r.act("toggleA", Vec::new()).unwrap();
    expect("a unmounted", shown(&r, "a"), None);
    let live = in_flight.borrow().join(",");
    expect("a's request let go", Some(live), Some("b"));
    let late = refused_as_stale(&mut r, a2, reply("late"));
    expect("a's late reply while unmounted", late, None);
    expect("a's late reply on b", shown(&r, "b"), Some("b:"));

    // a mounted again: a new instance asks afresh, and the old one's reply,
    // delivered while it lives, is refused and leaves it pending.
    r.act("toggleA", Vec::new()).unwrap();
    let remount = asked(&mut r);
    let a3 = ticket(&remount, "a");
    expect(
        "a remounted asks once",
        Some(remount.len().to_string()),
        Some("1"),
    );
    let stale = refused_as_stale(&mut r, a2, reply("stale"));
    expect("a's old reply on its new instance", stale, None);
    expect("a remounted shows a reply", shown(&r, "a"), Some("a:"));
    expect(
        "a remounted is pending",
        shown(&r, "pending-a"),
        Some("true"),
    );
    let _ = r.fulfill(a3, reply("a3"));
    expect("a's own reply", shown(&r, "a"), Some("a:a3"));
    let _ = r.fulfill(ticket(&again, "b"), reply("b2"));
    expect("b's reply after a's", shown(&r, "b"), Some("b:b2"));
    expect("b's reply leaves a", shown(&r, "a"), Some("a:a3"));
    found
}

fn compiled(source: &str) -> Plan {
    contract::compile(source).unwrap_or_else(|e| panic!("{e}"))
}

/// The plan with what mounts each component-owned resource's instance
/// dropped from its gate: a lowering that gates the row but never
/// unmounts it.
pub(super) fn never_unmounted(mut plan: Plan) -> Plan {
    let mut stripped = 0;
    for row in &mut plan.resources {
        if row.gate.len == 2 {
            row.gate.len = 1;
            stripped += 1;
        }
    }
    assert!(
        stripped > 0,
        "the seed's anchor: a resource with a mount entry"
    );
    plan
}

#[test]
fn each_instance_owns_its_request_and_unmounting_retires_it() {
    let found = explore(compiled(OWNED));
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn seeded_aliasing_a_missing_cancel_and_a_missing_unmount_are_each_refused() {
    let aliased = explore(compiled(ALIASED));
    for want in [
        "one row per instance: Some(\"1\")",
        "a's reply on b: Some(\"b:a1\")",
    ] {
        assert!(
            aliased.iter().any(|f| f.starts_with(want)),
            "one row for both instances must fail with {want:?}: {aliased:#?}"
        );
    }
    let uncancelled = explore(compiled(UNCANCELLED));
    for want in ["a's request let go", "b remounted asks again"] {
        assert!(
            uncancelled.iter().any(|f| f.starts_with(want)),
            "a request hiding lets nothing go must fail with {want:?}: {uncancelled:#?}"
        );
    }
    let kept = explore(never_unmounted(compiled(OWNED)));
    for want in [
        "b remounted shows the old answer: Some(\"b:b1\")",
        "a remounted shows a reply: Some(\"a:a1\")",
    ] {
        assert!(
            kept.iter().any(|f| f.starts_with(want)),
            "a row no unmount retires must fail with {want:?}: {kept:#?}"
        );
    }
}

/// One `Card` under an `if`, owning an upload.
const UPLOADER: &str = r##"shape Got
  phase: string
component App
  state showA = true
  action toggleA
    showA = not showA
  view
    column
      if showA
        Card(id="a")
component Card
  props
    id: string
  resource got = send(id) as shape Got
  view
    column
      text `${id}:${got.phase}` testId=id
      text `${pending(got)}` testId=`pending-${id}`
"##;

/// An upload under way when its instance is unmounted: mounted again at
/// the same arguments, the new instance uploads afresh, and the old
/// upload's progress and reply, delivered while it lives, are refused.
fn upload_across_a_remount(plan: Plan) -> Vec<String> {
    let mut found = Vec::new();
    let mut expect = |what: &str, got: Option<String>, want: Option<&str>| {
        if got.as_deref() != want {
            found.push(format!("{what}: {got:?}, want {want:?}"));
        }
    };
    let mut r = boot(plan, Receiver::default());
    let first = asked(&mut r);
    let Some(&(_, u1)) = first.first() else {
        return vec![format!("mount asks the upload: {first:?}")];
    };
    let start = || Outcome::Message(Message::upload_start());
    let _ = r.fulfill(u1, start());
    let progress = |l| Outcome::Message(Message::upload_progress(l, 4096));
    let _ = r.fulfill(u1, progress(1024));
    expect("progress shows", shown(&r, "a"), Some("a:1024/4096"));
    r.act("toggleA", Vec::new()).unwrap();
    expect("unmounted", shown(&r, "a"), None);
    r.act("toggleA", Vec::new()).unwrap();
    let again = asked(&mut r);
    let names: Vec<&str> = again.iter().map(|t| t.0.as_str()).collect();
    expect(
        "remount uploads afresh",
        Some(format!("{names:?}")),
        Some("[\"a\"]"),
    );
    expect("remount shows the old progress", shown(&r, "a"), Some("a:"));
    expect("remount is pending", shown(&r, "pending-a"), Some("true"));
    let late = refused_as_stale(&mut r, u1, progress(2048));
    expect("old progress on the new instance", late, None);
    let done = Outcome::Response(Response {
        status: 201,
        headers: Vec::new(),
        body: b"old".to_vec(),
    });
    let late = refused_as_stale(&mut r, u1, done);
    expect("old reply on the new instance", late, None);
    expect("old reply shows", shown(&r, "a"), Some("a:"));
    if let Some(&(_, u2)) = again.first() {
        let _ = r.fulfill(u2, start());
        let _ = r.fulfill(u2, reply("new"));
        expect("the new upload's reply", shown(&r, "a"), Some("a:new"));
    }
    found
}

#[test]
fn an_unmounted_instances_upload_never_reaches_its_next_instance() {
    let found = upload_across_a_remount(compiled(UPLOADER));
    assert!(found.is_empty(), "{found:#?}");
    // Seed: the row is gated but never unmounted, so the upload goes on
    // and lands on the instance mounted again.
    let kept = upload_across_a_remount(never_unmounted(compiled(UPLOADER)));
    for want in [
        "remount uploads afresh: Some(\"[]\")",
        "old reply on the new instance: Some(\"ticket",
    ] {
        assert!(
            kept.iter().any(|f| f.starts_with(want)),
            "a kept upload must fail with {want:?}: {kept:#?}"
        );
    }
}

/// Instance `id` hidden with `toggle` and shown again before the host takes
/// what was asked: the host is handed one request per live instance, each
/// held, and only `id`'s is new; the unmounted instance's, never sent, is
/// never handed out (LLP 1191 S4b). Every failure, in order.
fn remount_before_the_host_takes(plan: Plan, toggle: &str, id: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut r = boot(plan, Receiver::default());
    let before: Vec<u64> = r.pending().iter().map(|p| p.1).collect();
    let live = before.len();
    r.act(toggle, Vec::new()).unwrap();
    r.act(toggle, Vec::new()).unwrap();
    let handed = asked(&mut r);
    if handed.len() != live {
        found.push(format!(
            "one request per live instance: {handed:?}, want {live}"
        ));
    }
    for (tail, ticket) in &handed {
        if !r.holds(*ticket) {
            found.push(format!("{tail}'s ticket {ticket} handed out but not held"));
        }
    }
    let fresh: Vec<&String> = (handed.iter())
        .filter(|(_, t)| !before.contains(t))
        .map(|(tail, _)| tail)
        .collect();
    if fresh != [id] {
        found.push(format!(
            "the remounted instance asks afresh: {fresh:?}, want [{id:?}]"
        ));
    }
    for t in before.iter().filter(|t| !r.holds(**t)) {
        if handed.iter().any(|h| h.1 == *t) {
            found.push(format!("the unmounted instance's ticket {t} handed out"));
        }
    }
    found
}

#[test]
fn an_instance_remounted_before_the_host_takes_hands_out_only_its_own_request() {
    for (app, toggle, id) in [(UPLOADER, "toggleA", "a"), (OWNED, "toggleB", "b")] {
        let found = remount_before_the_host_takes(compiled(app), toggle, id);
        assert!(found.is_empty(), "{id}: {found:#?}");
    }
    // Seed: never unmounted, the upload goes on and nothing is asked afresh.
    let kept = remount_before_the_host_takes(never_unmounted(compiled(UPLOADER)), "toggleA", "a");
    let want = "the remounted instance asks afresh: []";
    assert!(
        kept.iter().any(|f| f.starts_with(want)),
        "a kept upload must fail with {want:?}: {kept:#?}"
    );
    // Seed: never unmounted, the GET is let go as an idle one is but its
    // request is not dropped from what the host is handed.
    let kept = remount_before_the_host_takes(never_unmounted(compiled(OWNED)), "toggleB", "b");
    for want in [
        "one request per live instance",
        "the unmounted instance's ticket",
    ] {
        assert!(
            kept.iter().any(|f| f.starts_with(want)),
            "a retired request left queued must fail with {want:?}: {kept:#?}"
        );
    }
}

/// An uploader whose argument changes before the host drains `take_requests`:
/// queues POST /a, then changes its arg to queue POST /b (so /a leaves pending
/// while still queued), then hides and remounts before `take_requests`.
const CHANGING_UPLOADER: &str = r##"shape Got
  phase: string
component App
  state show = true
  state tag = "a"
  action switchTag
    tag = "b"
  action toggle
    show = not show
  view
    column
      if show
        Card(id=tag)
component Card
  props
    id: string
  resource got = send(id) as shape Got
  view
    text `${id}:${got.phase}` testId=id
"##;

#[test]
fn an_unmounted_instance_purges_superseded_queued_requests_too() {
    let mut r = boot(compiled(CHANGING_UPLOADER), Receiver::default());
    // Queue POST /a (on boot), then switch arg to queue POST /b before draining.
    r.act("switchTag", Vec::new()).unwrap();
    // Hide (unmount) and remount, still without draining `take_requests`.
    r.act("toggle", Vec::new()).unwrap();
    r.act("toggle", Vec::new()).unwrap();
    let handed = asked(&mut r);
    assert_eq!(
        handed.len(),
        1,
        "only the remounted instance's fresh POST may be handed out: {handed:?}"
    );
    assert_eq!(handed[0].0, "b", "live instance asks at current arg b");
    assert!(
        r.holds(handed[0].1),
        "handed-out ticket {} must be the live instance's held ticket",
        handed[0].1
    );
    // Seed: without mount retirement, the superseded /a POST stays queued beside /b.
    let mut seeded = boot(
        never_unmounted(compiled(CHANGING_UPLOADER)),
        Receiver::default(),
    );
    seeded.act("switchTag", Vec::new()).unwrap();
    seeded.act("toggle", Vec::new()).unwrap();
    seeded.act("toggle", Vec::new()).unwrap();
    let seeded_handed = asked(&mut seeded);
    assert!(
        seeded_handed.iter().any(|(tail, _)| tail == "a"),
        "seed must leave the superseded /a POST queued: {seeded_handed:?}"
    );
}

/// Two instances of a component that owns a mutation, each outside every
/// region: a send from one lands on that one, and its `then` runs there.
const SAVERS: &str = r##"shape Got
  phase: string
component App
  view
    column
      Saver(id="a")
      Saver(id="b")
component Saver
  props
    id: string
  state note = "-"
  mutation saved as shape Got then landed
  action save
    send saved = receive(id)
  action landed
    match saved
      case some(g)
        note = `${id}:${g.phase}`
      case none
        note = "none"
  view
    column
      button press=save testId=`save-${id}`
        text "save"
      text note testId=`note-${id}`
"##;

fn press<D: DataSource>(r: &mut Runner<D>, id: &str) {
    let key = r.kernel().find_first_by_test_id(id).unwrap();
    let view = r.kernel().node_by_key(key).unwrap().id;
    r.dispatch(view, Event::Press).unwrap();
}

#[test]
fn each_instance_owns_its_mutation_and_its_then() {
    let mut r = boot(contract::compile(SAVERS).unwrap(), Receiver::default());
    assert!(asked(&mut r).is_empty(), "nothing is sent at mount");
    press(&mut r, "save-b");
    press(&mut r, "save-a");
    let sent = asked(&mut r);
    let order: Vec<&str> = sent.iter().map(|t| t.0.as_str()).collect();
    assert_eq!(order, ["b", "a"], "each send is its instance's own");
    r.fulfill(sent[1].1, reply("one")).unwrap();
    r.land_then();
    assert_eq!(shown(&r, "note-a").as_deref(), Some("a:one"));
    assert_eq!(shown(&r, "note-b").as_deref(), Some("-"), "a's reply on b");
    r.fulfill(sent[0].1, reply("two")).unwrap();
    r.land_then();
    assert_eq!(shown(&r, "note-b").as_deref(), Some("b:two"));
    assert_eq!(shown(&r, "note-a").as_deref(), Some("a:one"), "b's on a");
}

/// `k` instances of `Card`, each under its own `if`.
fn many(k: usize) -> String {
    let mut s = String::from("shape Got\n  phase: string\ncomponent App\n");
    for i in 0..k {
        s += &format!("  state show{i} = true\n  action toggle{i}\n    show{i} = not show{i}\n");
    }
    s += "  view\n    column\n";
    for i in 0..k {
        s += &format!("      if show{i}\n        Card(id=\"c{i}\")\n");
    }
    s + "component Card\n  props\n    id: string\n  resource got = receive(id) as shape Got\n  view\n    text `${id}:${got.phase}` testId=id\n"
}

/// Seed: the plan with every instance's row gated, and mounted, on the
/// first instance's arm: a lifting that gates each row on the wrong `if`.
pub(super) fn gated_on_the_first(mut plan: Plan) -> Plan {
    let first = plan.resources[0].gate;
    assert_eq!(first.len, 2, "the seed's anchor: a gate and a mount entry");
    for row in &mut plan.resources {
        row.gate = first;
    }
    plan
}

/// The cost law (W10), per kind of operation over `k` instances owning one
/// resource each: a mount asks `k`; hiding one instance lets exactly one
/// request go and asks nothing; showing it again asks exactly one. Counts
/// that break it, in order.
fn counted(plan: Plan) -> Vec<String> {
    let k = plan.resources.len();
    let receiver = Receiver::default();
    let in_flight = receiver.in_flight.clone();
    let started = std::time::Instant::now();
    let mut r = boot(plan, receiver);
    let mut found = Vec::new();
    let mut law = |what: &str, got: usize, bound: usize| {
        if got != bound {
            found.push(format!("{what}: {got}, bound {bound}"));
        }
    };
    law("asks at mount", asked(&mut r).len(), k);
    r.act("toggle0", Vec::new()).unwrap();
    law("asks on hiding one", asked(&mut r).len(), 0);
    law("still in flight", in_flight.borrow().len(), k - 1);
    r.act("toggle0", Vec::new()).unwrap();
    law("asks on showing one", asked(&mut r).len(), 1);
    eprintln!("k = {k}: {:?}", started.elapsed());
    found
}

#[test]
fn the_cost_law_holds_at_two_and_sixteen_instances_and_refuses_its_seed() {
    for k in [2, 16] {
        let found = counted(compiled(&many(k)));
        assert!(found.is_empty(), "k = {k}: {found:#?}");
    }
    // Seed: the same 16 instances and the same toggle of one, every row
    // gated on that one's arm: showing it asks all 16.
    let found = counted(gated_on_the_first(compiled(&many(16))));
    for want in [
        "still in flight: 0, bound 15",
        "asks on showing one: 16, bound 1",
    ] {
        assert!(found.iter().any(|f| f == want), "{want:?}: {found:#?}");
    }
}
