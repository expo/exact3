//! Caltrain's app sources through the door, hostless (LLP 1172.005 E20): each check runs on the
//! interim and on a seeded engine, which it must refuse.
use exact_core_engine::{CoreEngine, DEFAULT_VIEWPORT};
use exact_engine_api::*;
use exact_engine_calls::{AppSources, Calling, Capability};
use exact_engine_carrier::Adapter;
use exact_plan::Value;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;

type Checked = Result<(), String>;
macro_rules! ensure {
    ($cond:expr, $($why:tt)+) => {
        if !$cond {
            return Err(format!($($why)+));
        }
    };
}

struct Fixed;
impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}

const CALTRAIN_CORE_SLICE: &str = r#"shape Location
  lat: number
  lon: number

shape Station
  id: string
  name: string
  zone: number
  distance: number

shape Departure
  id: string
  train: number
  service: string
  headsign: string
  at: number

component App
  state picking = false
  state query = ""
  state nowMs = 1787915400000
  resource location = defaultLocation() as shape Location
  resource chosen = station("mv", location) as shape Station
  resource northBoard = board("mv", "north", nowMs) as shape Departure[]
  resource nearby = nearest(location, 3) as shape Station[]
  resource allStations = stations(location) as shape Station[]
  resource matches = search(query, location) as shape Station[]
  action openPicker
    picking = true
  action setQuery(v: string)
    query = v
  view
    column
      button press=openPicker testId="change-station"
        text chosen.name
      if picking
        input value=query input=setQuery aria-label="Search stations" testId="station-search"
      for s in nearby key=s.id
        text s.name
"#;

fn plan(app: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../apps/{app}/app.contract"));
    contract::compile_path(&path)
        .expect("the app compiles")
        .encode()
}

fn calling(app: &str) -> Calling<AppSources> {
    let bytes = if app == "caltrain" {
        contract::compile(CALTRAIN_CORE_SLICE)
            .expect("caltrain slice compiles")
            .encode()
    } else {
        plan(app)
    };
    Calling::<AppSources>::new(&bytes, 1, Box::new(Fixed), DEFAULT_VIEWPORT).unwrap()
}

/// One app function run: whether an engine call was in progress, and whether it ran on a
/// thread other than the engine's.
struct Ran {
    source: String,
    inside: bool,
    off_thread: bool,
}

/// The test carrier: Caltrain's own crate through the adapter, each call on a thread of its own.
struct Carrier {
    adapter: Adapter<caltrain_data::Caltrain>,
    inside: Arc<AtomicBool>,
    ran: Vec<Ran>,
}
impl Carrier {
    fn answer(&mut self, call: &Call<Capability>) -> Reply {
        let engine = std::thread::current().id();
        let (inside, adapter) = (self.inside.clone(), &mut self.adapter);
        let (reply, inside, worker) = std::thread::scope(|s| {
            s.spawn(move || {
                let inside = inside.load(SeqCst);
                (
                    adapter.answer(&call.source, &call.args),
                    inside,
                    std::thread::current().id(),
                )
            })
            .join()
            .unwrap()
        });
        self.ran.push(Ran {
            source: call.source.clone(),
            inside,
            off_thread: worker != engine,
        });
        reply
    }
}

/// An engine driven as a host drives it, with every engine call marked while it runs.
struct Drive<E> {
    engine: E,
    inside: Arc<AtomicBool>,
    carrier: Rc<RefCell<Carrier>>,
}
impl<E: Calls<Capability = Capability>> Drive<E> {
    fn within<R>(&mut self, act: impl FnOnce(&mut E) -> R) -> R {
        self.inside.store(true, SeqCst);
        let out = act(&mut self.engine);
        self.inside.store(false, SeqCst);
        out
    }
    fn open(&mut self) -> Checked {
        let opened = self.within(|e| e.open("/"));
        ensure!(opened.is_ok(), "open: {opened:?}");
        Ok(())
    }
    fn calls(&mut self) -> Vec<Call<Capability>> {
        self.within(|e| e.take_calls())
    }
    fn answer(&mut self, call: &Call<Capability>) -> Reply {
        self.carrier.borrow_mut().answer(call)
    }
    fn deliver(&mut self, call: &Call<Capability>, reply: Reply) -> Verdict {
        self.within(|e| e.deliver(&call.capability, reply))
    }
    /// Answer every released call, in order, until none is released.
    fn settle(&mut self) {
        loop {
            let calls = self.calls();
            if calls.is_empty() {
                return;
            }
            for call in calls {
                let reply = self.answer(&call);
                self.deliver(&call, reply);
            }
        }
    }
    fn input(&mut self, event: Event) -> Checked {
        let queued = self.within(|e| e.post(event));
        ensure!(queued == Verdict::Queued, "post: {queued:?}");
        let ran = self.within(|e| e.run());
        ensure!(ran == Verdict::Accepted, "run: {ran:?}");
        Ok(())
    }
    fn node(&mut self, test_id: &str) -> Result<Node, String> {
        let question = Question::Find {
            test_id: test_id.into(),
        };
        match self.within(|e| e.sync(question)) {
            Ok(Answered::Node(Some(node))) => Ok(node),
            other => Err(format!("{test_id}: {other:?}")),
        }
    }
    /// The turns' writes since `from`, as `(name, value)`.
    fn writes(&self, from: u64) -> Vec<(String, String)> {
        let turns = self.engine.turns(from);
        let writes = turns.iter().flat_map(|t| &t.writes);
        writes.map(|w| (w.slot.clone(), w.value.clone())).collect()
    }
    fn turn_count(&self) -> u64 {
        self.engine.turns(0).len() as u64
    }
}

fn drive<E>(engine: E, carrier: Rc<RefCell<Carrier>>) -> Drive<E> {
    let inside = carrier.borrow().inside.clone();
    Drive {
        engine,
        inside,
        carrier,
    }
}
fn carrier() -> Rc<RefCell<Carrier>> {
    Rc::new(RefCell::new(Carrier {
        adapter: Adapter(caltrain_data::Caltrain),
        inside: Arc::default(),
        ran: vec![],
    }))
}

fn args(call: &Call<Capability>) -> Vec<Value> {
    match Value::from_bytes(&call.args) {
        Ok(Value::List(items)) => items.to_vec(),
        other => panic!("{other:?}"),
    }
}
fn named<'a>(calls: &'a [Call<Capability>], source: &str) -> Vec<&'a Call<Capability>> {
    calls.iter().filter(|c| c.source == source).collect()
}

/// `nearby = nearest(location, 3)`: the location's call first, then `nearest` on its value,
/// whose answer the record shows written.
fn the_slice<E: Calls<Capability = Capability>>(d: &mut Drive<E>) -> Checked {
    d.open()?;
    let calls = d.calls();
    ensure!(
        calls.first().is_some_and(|c| c.source == "defaultLocation"),
        "first work: {:?}",
        calls.first()
    );
    ensure!(
        args(&calls[0]).is_empty(),
        "defaultLocation takes no arguments"
    );
    ensure!(
        d.engine.take_work().is_empty(),
        "an app source is not HTTP work"
    );
    let location = d.answer(&calls[0]);
    let from = d.turn_count();
    let verdict = d.deliver(&calls[0], location);
    ensure!(verdict == Verdict::Accepted, "location: {verdict:?}");
    let wrote = d.writes(from);
    ensure!(
        wrote
            .iter()
            .any(|(n, v)| n == "location" && v == "[37.3947,-122.0763]"),
        "location: {wrote:?}"
    );
    let issued = d.calls();
    let nearest = named(&issued, "nearest");
    ensure!(
        nearest.len() == 1,
        "after the location, nearest once: {issued:?}"
    );
    let at = Value::record(vec![Value::Number(37.3947), Value::Number(-122.0763)]);
    ensure!(
        args(nearest[0]) == [at, Value::Number(3.)],
        "nearest: {:?}",
        args(nearest[0])
    );
    let reply = d.answer(nearest[0]);
    let from = d.turn_count();
    let verdict = d.deliver(nearest[0], reply);
    ensure!(verdict == Verdict::Accepted, "nearest: {verdict:?}");
    let turns = d.engine.turns(from);
    let record = &turns[0];
    ensure!(
        record.cause == Cause::Deliver(<CoreEngine>::info(&nearest[0].capability).ticket),
        "{:?}",
        record.cause
    );
    let nearby = r#"[["mv","Mountain View",4,0],["sunnyvale","Sunnyvale",4,4377],["paloalto","Palo Alto",3,9514]]"#;
    ensure!(
        record
            .writes
            .iter()
            .any(|w| w.slot == "nearby" && w.value == nearby),
        "record: {:?}",
        record.writes
    );
    Ok(())
}

/// No app function runs while an engine call is in progress, and each runs off its thread.
fn later_only(carrier: &Carrier) -> Checked {
    ensure!(!carrier.ran.is_empty(), "no app function ran");
    for ran in &carrier.ran {
        ensure!(!ran.inside, "{} ran inside an engine call", ran.source);
        ensure!(ran.off_thread, "{} ran on the engine's thread", ran.source);
    }
    Ok(())
}

/// A value of another type is refused with its cause and writes nothing.
fn wrong_type_refused<E: Calls<Capability = Capability>>(d: &mut Drive<E>) -> Checked {
    d.open()?;
    let calls = d.calls();
    let location = &calls[0];
    let wrong = Value::list(vec![Value::str("not a location")]).to_bytes();
    let from = d.turn_count();
    let verdict = d.deliver(location, Reply::Called(Ok(wrong)));
    ensure!(
        verdict == Verdict::ReplyRefused,
        "a wrong type: {verdict:?}"
    );
    ensure!(
        d.writes(from).is_empty(),
        "a wrong type wrote {:?}",
        d.writes(from)
    );
    let again = d.deliver(location, d_answer_location());
    ensure!(
        again == Verdict::Consumed,
        "an invalid reply spends its call: {again:?}"
    );
    Ok(())
}
fn d_answer_location() -> Reply {
    let at = Value::record(vec![Value::Number(37.3947), Value::Number(-122.0763)]);
    Reply::Called(Ok(at.to_bytes()))
}

/// On the station picker, `search` asked for "m", then "", then "m": the first call is
/// cancelled and its late answer applies nothing; the third is a capability of its own.
fn cancelled_and_equal_calls<E: Calls<Capability = Capability>>(d: &mut Drive<E>) -> Checked {
    d.open()?;
    d.settle();
    let change = d.node("change-station")?;
    d.input(Event::Press { node: change })?;
    d.settle();
    let field = d.node("station-search")?;
    let mut asked = vec![];
    for text in ["m", "", "m"] {
        d.input(Event::Text {
            node: field,
            text: text.into(),
        })?;
        asked.extend(d.calls().into_iter().filter(|c| c.source == "search"));
    }
    ensure!(asked.len() == 3, "three searches: {asked:?}");
    let ticket = |c: &Call<Capability>| <CoreEngine>::info(&c.capability).ticket;
    let cancelled = d.within(|e| e.take_cancelled());
    ensure!(
        cancelled.contains(&ticket(&asked[0])) && cancelled.contains(&ticket(&asked[1])),
        "cancelled: {cancelled:?}"
    );
    ensure!(
        asked[0].args == asked[2].args && ticket(&asked[0]) != ticket(&asked[2]),
        "equal calls share a capability"
    );
    let late = d.answer(&asked[0]);
    let from = d.turn_count();
    let verdict = d.deliver(&asked[0], late);
    ensure!(verdict == Verdict::Cancelled, "late answer: {verdict:?}");
    ensure!(
        d.writes(from).is_empty(),
        "late answer wrote {:?}",
        d.writes(from)
    );
    let current = d.answer(&asked[2]);
    let verdict = d.deliver(&asked[2], current);
    ensure!(verdict == Verdict::Accepted, "current answer: {verdict:?}");
    ensure!(
        d.writes(from).iter().any(|(n, _)| n == "matches"),
        "matches not written"
    );
    Ok(())
}

/// The calls the open releases, answered in reverse, land as answered in order.
fn any_order<E: Calls<Capability = Capability>>(
    d: &mut Drive<E>,
    reverse: bool,
) -> Result<Vec<(String, String)>, String> {
    d.open()?;
    loop {
        let mut calls = d.calls();
        if calls.is_empty() {
            break;
        }
        if reverse {
            calls.reverse();
        }
        for call in calls {
            let reply = d.answer(&call);
            d.deliver(&call, reply);
        }
    }
    // The last write of each name, in turn order: the state the answers settled in.
    let last: std::collections::BTreeMap<_, _> = d.writes(1).into_iter().collect();
    Ok(last.into_iter().collect())
}

/// Hello and notes have no app source, so their hosts construct the engine that issues none;
/// over notes even the calling engine issues only HTTP work.
fn none_without_app_sources<E: Calls<Capability = Capability>>(d: &mut Drive<E>) -> Checked {
    for app in ["hello", "notes"] {
        let names = CoreEngine::app_sources(&plan(app))?;
        ensure!(names.is_empty(), "{app} has app sources {names:?}");
    }
    d.open()?;
    let calls = d.calls();
    ensure!(calls.is_empty(), "notes issued calls: {calls:?}");
    ensure!(
        !d.engine.take_work().is_empty(),
        "notes asks its list over HTTP"
    );
    Ok(())
}

/// The engine without calls refuses Caltrain at open, as before this interface: a host that
/// did not select the calling engine for a plan with app sources is told so at once.
#[test]
fn without_calls_caltrain_declares_app_sources() {
    let names = CoreEngine::app_sources(&plan("caltrain")).unwrap();
    assert!(names.contains(&"defaultLocation".to_string()));
}

#[test]
fn caltrain_opens_and_nearby_follows_its_location() {
    let carrier = carrier();
    let mut d = drive(calling("caltrain"), carrier.clone());
    the_slice(&mut d).unwrap();
    later_only(&carrier.borrow()).unwrap();
}

/// With the build's bake (`resources.initial`), the first frame's data is compiled and the open
/// asks nothing; a call leaves only when an argument changes, here the station search.
#[test]
fn a_baked_plan_declares_caltrain_app_sources() {
    let plan = caltrain::build().expect("Caltrain bakes").encode();
    let names = CoreEngine::app_sources(&plan).unwrap();
    assert_eq!(
        names,
        [
            "board",
            "defaultLocation",
            "nearest",
            "search",
            "station",
            "stations",
        ]
    );
}

#[test]
fn every_app_source_is_issued_and_answered_once() {
    let names = CoreEngine::app_sources(&plan("caltrain")).unwrap();
    let want = [
        "board",
        "defaultLocation",
        "nearest",
        "search",
        "station",
        "stations",
    ];
    assert_eq!(names, want);
    let carrier = carrier();
    let mut d = drive(calling("caltrain"), carrier.clone());
    d.open().unwrap();
    d.settle();
    for name in want {
        let ran = carrier
            .borrow()
            .ran
            .iter()
            .filter(|r| r.source == name)
            .count();
        assert!(ran >= 1, "{name} never ran");
    }
    later_only(&carrier.borrow()).unwrap();
}

#[test]
fn a_wrong_type_is_refused_and_names_its_cause() {
    let mut d = drive(calling("caltrain"), carrier());
    wrong_type_refused(&mut d).unwrap();
    let cause = d.engine.source().unwrap().refusal(1).unwrap();
    assert!(
        cause.contains("defaultLocation answered a value that is not its declared type"),
        "{cause}"
    );
}

#[test]
fn a_cancelled_calls_late_answer_applies_nothing_and_equal_calls_are_two() {
    cancelled_and_equal_calls(&mut drive(calling("caltrain"), carrier())).unwrap();
}

#[test]
fn answers_land_the_same_in_any_order() {
    let forward = any_order(&mut drive(calling("caltrain"), carrier()), false).unwrap();
    let reverse = any_order(&mut drive(calling("caltrain"), carrier()), true).unwrap();
    assert_eq!(forward, reverse);
    assert!(forward.iter().any(|(n, _)| n == "nearby"));
}

#[test]
fn a_plan_without_app_sources_issues_none() {
    none_without_app_sources(&mut drive(calling("notes"), carrier())).unwrap();
}

#[test]
fn refused_or_rolled_back_app_call_emits_no_phantom_write_and_does_not_leak() {
    let answer = |n: f64| Reply::Called(Ok(Value::record(vec![Value::Number(n)]).to_bytes()));
    let make = |source: &str| {
        let mut plan = contract::compile(source).unwrap();
        plan.fetches.clear();
        let bytes = plan.encode();
        let mut engine =
            Calling::<AppSources>::new(&bytes, 7, Box::new(Fixed), DEFAULT_VIEWPORT).unwrap();
        engine.open("/").unwrap();
        engine
    };

    // Case 1: commit refused in both fulfill_inner and release_failed_as_asked.
    {
        let mut engine = make(
            r#"shape Boxed
  n: number
source fetchBox(k: number) as shape Boxed
  url "https://calls.example/{k}"
component App
  state k = 1
  resource r = fetchBox(k) as shape Boxed else empty(n=1)
  action bump
    k = k + 1
  view
    column
      button "Bump" press=bump testId="bump"
      for i in range(10 / r.n) key=i
        text `${i}`
      if failed(r)
        for j in range(1 / (r.n - 1)) key=j
          text `${j}`
"#,
        );
        let [call] = engine.take_calls().try_into().unwrap();
        let from = engine.turns(0).len() as u64;
        assert_eq!(
            engine.deliver(&call.capability, answer(0.)),
            Verdict::CommitRefused
        );
        assert!(engine.turns(from)[0].writes.is_empty());

        // Subsequent valid delivery records only its own write and leaks no prior target.
        let Ok(Answered::Node(Some(bump))) = engine.sync(Question::Find {
            test_id: "bump".into(),
        }) else {
            panic!("bump button");
        };
        assert_eq!(engine.post(Event::Press { node: bump }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        let [next] = engine.take_calls().try_into().unwrap();
        let from = engine.turns(0).len() as u64;
        assert_eq!(
            engine.deliver(&next.capability, answer(5.)),
            Verdict::Accepted
        );
        let writes = &engine.turns(from)[0].writes;
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].slot, "r");
        assert_eq!(writes[0].value, "[5]");
    }

    // Case 2: trapped reply rolled back to placeholder or prior accepted value via release_failed_as_asked.
    {
        let mut engine = make(
            r#"shape Boxed
  n: number
source fetchBox(k: number) as shape Boxed
  url "https://calls.example/{k}"
component App
  state k = 1
  resource r = fetchBox(k) as shape Boxed else empty(n=1)
  action bump
    k = k + 1
  view
    column
      button "Bump" press=bump testId="bump"
      for i in range(10 / r.n) key=i
        text `${i}`
"#,
        );
        let [first] = engine.take_calls().try_into().unwrap();
        let from = engine.turns(0).len() as u64;
        // A source with numbered subscriptions reports the refusal of the
        // reply it released; the release still writes nothing and holds nothing.
        assert_eq!(
            engine.deliver(&first.capability, answer(0.)),
            Verdict::CommitRefused
        );
        assert!(engine.turns(from)[0].writes.is_empty());

        let Ok(Answered::Node(Some(bump))) = engine.sync(Question::Find {
            test_id: "bump".into(),
        }) else {
            panic!("bump button");
        };
        assert_eq!(engine.post(Event::Press { node: bump }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        let [second] = engine.take_calls().try_into().unwrap();
        let from = engine.turns(0).len() as u64;
        assert_eq!(
            engine.deliver(&second.capability, answer(5.)),
            Verdict::Accepted
        );
        assert_eq!(engine.turns(from)[0].writes.len(), 1);
        assert_eq!(engine.turns(from)[0].writes[0].value, "[5]");

        assert_eq!(engine.post(Event::Press { node: bump }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        let [third] = engine.take_calls().try_into().unwrap();
        let from = engine.turns(0).len() as u64;
        assert_eq!(
            engine.deliver(&third.capability, answer(0.)),
            Verdict::CommitRefused
        );
        assert!(engine.turns(from)[0].writes.is_empty());
    }

    // Case 3: trapping derive after call delivery -> CommitRefused with no phantom write.
    {
        let mut engine = make(
            r#"shape Boxed
  n: number
source fetchBox(k: number) as shape Boxed
  url "https://calls.example/{k}"
component App
  state k = 1
  resource r = fetchBox(k) as shape Boxed else empty(n=1)
  derive boom = 1 / (r.n - 2)
  view
    column
      text `${r.n}|${boom}`
"#,
        );
        let [call] = engine.take_calls().try_into().unwrap();
        let from = engine.turns(0).len() as u64;
        assert_eq!(
            engine.deliver(&call.capability, answer(2.)),
            Verdict::CommitRefused
        );
        assert!(engine.turns(from)[0].writes.is_empty());
    }
}

#[path = "caltrain/seeds.rs"]
mod seeds;
