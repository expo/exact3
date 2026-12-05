//! What a session records of an engine, replayed into another (LLP 1190 C10,
//! `1190/replay-identity`): each turn's input by the id the first engine gave, each
//! presentation operation where it stood, and no lookup.
use super::*;

fn compiled(source: &str) -> Plan {
    Plan::decode(&contract::compile(source).unwrap().encode()).unwrap()
}

/// A field that shows while the mode is not `empty`, and the count of its edits.
const ONE_FIELD: &str = r#"component App
  state mode = "a"
  state hits = 0
  action set(v: string)
    mode = v
  action hit(v: string)
    hits = hits + 1
  view
    column
      text "set" input=set testId="set"
      if mode != "empty"
        input value="x" input=hit aria-label="go" testId="go"
"#;

/// Two fields that show while the mode is not `empty`, each with the count of its edits.
const TWO_FIELDS: &str = r#"component App
  state mode = "a"
  state ones = 0
  state twos = 0
  action set(v: string)
    mode = v
  action one(v: string)
    ones = ones + 1
  action two(v: string)
    twos = twos + 1
  view
    column
      text "set" input=set testId="set"
      if mode != "empty"
        input value="x" input=one aria-label="one" testId="one"
        input value="y" input=two aria-label="two" testId="two"
"#;

/// A presentation operation as a session records it between two turns
/// (`session/src/state.rs`, `between`): a take, and an acknowledgement its engine
/// accepted, by its revision.
#[derive(Clone, Copy)]
enum Presented {
    Take,
    Acknowledge(u64),
}

/// An engine driven as a session drives one, with what the session records of it: each
/// presentation operation beside the count of turns before it. Each turn's input is read
/// from the engine's own journal. A lookup is not recorded.
struct Recorder<E: Engine> {
    engine: E,
    between: Vec<(usize, Presented)>,
}

impl<E: Engine> Recorder<E> {
    /// Take the next revision and acknowledge it, as a host that presents each does.
    fn present(&mut self) {
        let at = self.engine.turns(0).len();
        self.between.push((at, Presented::Take));
        if let Some(revision) = self.engine.take_revision().unwrap() {
            let h = revision.header;
            let shown = Acknowledgement::new(h.session, h.revision, h.generation);
            assert_eq!(self.engine.acknowledge(shown), Verdict::Accepted);
            self.between.push((at, Presented::Acknowledge(h.revision)));
        }
    }

    /// The node `name` names: a lookup, which no journal holds.
    fn find(&mut self, name: &str) -> u32 {
        let test_id = name.into();
        match self.engine.sync(Question::Find { test_id }) {
            Ok(Answered::Node(Some(node))) => node,
            other => panic!("{name}: {other:?}"),
        }
    }

    /// Type into the node `name` names, by the id the lookup gives.
    fn text(&mut self, name: &str, text: &str) {
        let (node, text) = (self.find(name), text.into());
        assert_eq!(
            self.engine.post(Event::Text { node, text }),
            Verdict::Queued
        );
        assert_eq!(self.engine.run(), Verdict::Accepted, "{name}");
    }
}

/// One call a session's driver makes.
#[derive(Clone, Copy)]
enum Made {
    Present,
    Find(&'static str),
    Text(&'static str, &'static str),
}

/// What a session of `calls` records of `engine`: its turns and its presentation
/// operations.
fn recorded<E: Engine>(engine: E, calls: &[Made]) -> (Vec<Turn>, Vec<(usize, Presented)>) {
    let between = Vec::new();
    let mut live = Recorder { engine, between };
    assert!(live.engine.open("/").is_ok());
    for call in calls {
        match *call {
            Made::Present => live.present(),
            Made::Find(name) => drop(live.find(name)),
            Made::Text(name, text) => live.text(name, text),
        }
    }
    (live.engine.turns(0), live.between)
}

/// A record replayed into `engine` as a session replays its journal into a replacement
/// (`session/src/state.rs`, `replay`): each presentation operation where it stood, an
/// acknowledgement given the stamp of the revision the replacement gave, and each turn's
/// input as it was recorded, by the id the first engine gave. Nothing else is called.
fn replayed<E: Engine>(mut engine: E, turns: &[Turn], between: &[(usize, Presented)]) -> Vec<Turn> {
    let mut taken = None;
    for i in 0..=turns.len() {
        for (_, operation) in between.iter().filter(|(at, _)| *at == i) {
            match *operation {
                Presented::Take => {
                    if let Some(revision) = engine.take_revision().unwrap() {
                        let h = revision.header;
                        taken = Some(Acknowledgement::new(h.session, h.revision, h.generation));
                    }
                }
                Presented::Acknowledge(revision) => {
                    if let Some(stamp) = taken.filter(|stamp| stamp.revision == revision) {
                        engine.acknowledge(stamp);
                    }
                }
            }
        }
        match turns.get(i).map(|turn| &turn.cause) {
            Some(Cause::Open(url)) => drop(engine.open(url)),
            Some(Cause::Event(event)) => {
                engine.post(event.clone());
                engine.run();
            }
            Some(other) => panic!("a turn no script makes: {other:?}"),
            None => {}
        }
    }
    engine.turns(0)
}

/// The first turn of a record that a replay gives otherwise, as a session's rebuild
/// compares them: whole.
fn first_apart(recorded: &[Turn], again: &[Turn]) -> Option<String> {
    let i = (0..recorded.len().max(again.len())).find(|&i| recorded.get(i) != again.get(i))?;
    let (now, was) = (again.get(i), recorded.get(i));
    Some(format!("turn {i} replays as {now:?}, not {was:?}"))
}

type Session = (&'static str, &'static str, &'static [Made]);

/// Three sessions that remove a field and mount it again, and type into it. They differ
/// in where the lookup of the remounted field stands: after the revision that shows it;
/// before that revision, with the typing; and before it for two fields, the second
/// looked up first.
const SESSIONS: [Session; 3] = {
    use Made::{Find, Present, Text};
    const EMPTY: Made = Text("set", "empty");
    const SHOWN: Made = Text("set", "a");
    [
        (
            "typed after the revision that shows the field",
            ONE_FIELD,
            &[
                Present,
                EMPTY,
                Present,
                SHOWN,
                Present,
                Text("go", "typed"),
                Present,
            ],
        ),
        (
            "typed before the revision that shows the field",
            ONE_FIELD,
            &[Present, EMPTY, Present, SHOWN, Text("go", "typed"), Present],
        ),
        (
            "two fields looked up against their order",
            TWO_FIELDS,
            &[
                Present,
                EMPTY,
                Present,
                SHOWN,
                Find("two"),
                Find("one"),
                Present,
                Text("two", "typed"),
                Present,
            ],
        ),
    ]
};

/// Each session of `SESSIONS` that does not replay on the engines `make` builds, with
/// its first turn that replays otherwise.
fn apart<E: Engine>(make: &dyn Fn(&Plan) -> E) -> Vec<String> {
    let replay = |(name, source, calls): &Session| {
        let plan = compiled(source);
        let (turns, between) = recorded(make(&plan), calls);
        let again = replayed(make(&plan), &turns, &between);
        first_apart(&turns, &again).map(|apart| format!("{name}: {apart}"))
    };
    SESSIONS.iter().filter_map(replay).collect()
}

fn core_engine(plan: &Plan) -> CoreEngine {
    hosts(plan, false).unwrap().0.engine
}

fn current_engine(plan: &Plan) -> CoreEngine {
    reference_host(plan).unwrap().engine
}

/// What a session records of the current engine replays into another to the same turns
/// (LLP 1190 C10): its events name nodes by the ids the first engine gave, and the
/// replacement gives each node that id again. A record whose last event names an id the
/// engine gave no node is the seed: it replays as another turn.
#[test]
fn the_current_engine_replays_what_a_session_records() {
    assert_eq!(apart(&current_engine), Vec::<String>::new());
    let (_, source, calls) = SESSIONS[0];
    let plan = compiled(source);
    let (mut turns, between) = recorded(current_engine(&plan), calls);
    let last = turns.len() - 1;
    let Cause::Event(Event::Text { node, .. }) = &mut turns[last].cause else {
        panic!("the session's last turn is its typing");
    };
    *node = u32::MAX;
    let again = replayed(current_engine(&plan), &turns, &between);
    let apart = first_apart(&turns, &again).expect("an id no node holds replays as it was");
    assert!(
        apart.starts_with(&format!("turn {last} replays as ")),
        "{apart}"
    );
}

/// THE AWAITED PROPERTY (LLP 1190, `1190/replay-identity`): what a session records of the
/// core replays into another to the same turns. It fails while the core gives a node
/// mounted in a slot used again its id at the first lookup or publication that reads it:
/// a session's record holds neither the lookup nor its place.
#[test]
#[ignore = "awaited: the core numbers a remounted node at its first lookup, which a session's record does not hold"]
fn the_core_replays_what_a_session_records() {
    assert_eq!(apart(&core_engine), Vec::<String>::new());
}

/// A KNOWN LIMIT, kept so that the awaited property above stays the failure it records
/// and its repair has a test to turn over. Each assertion is today's outcome on the
/// core. A session whose lookups of a node all follow the revision that shows it
/// replays. One that looks a remounted field up and types into it before that revision
/// does not: replayed, the id the lookup gave names nothing when the typing arrives. One
/// that looks two remounted fields up against their order does not: replayed, the
/// revision numbers them in its own order and the typing reaches the other field.
#[test]
fn known_limit_the_core_numbers_a_remounted_node_at_its_first_lookup() {
    let apart = apart(&core_engine);
    println!("{}", apart.join("\n"));
    let [nothing, another] = &apart[..] else {
        panic!("two sessions do not replay on the core: {apart:?}");
    };
    assert!(
        nothing.starts_with("typed before the revision that shows the field: turn 3 replays as ")
            && nothing.contains("verdict: CommitRefused")
            && nothing.contains("verdict: Accepted"),
        "{nothing}"
    );
    let (ones, twos) = (
        another.find("slot: \"ones\""),
        another.find("slot: \"twos\""),
    );
    assert!(
        another.starts_with("two fields looked up against their order: turn 3 replays as ")
            && !another.contains("CommitRefused")
            && matches!((ones, twos), (Some(ones), Some(twos)) if ones < twos),
        "{another}"
    );
}
