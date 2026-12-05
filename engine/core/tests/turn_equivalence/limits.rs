//! The laws of correspondence (LLP 1190 C10). Two the verdict once passed by run with the
//! suite, each with the seed that shows it: an authored node both engines omit from their
//! places under an eager list, and one live node an engine states at two places.
//!
//! Two more are known limits, which the verdict and the readers' own tests do not refuse:
//! two nodes `Find` resolves before their host is shown either, which read as one, and a
//! reader that exchanges the places of a windowed list, a row's holder and the row's
//! view, which its own test takes at its word. Each `known_limit_` test holds today's
//! outcome of one, so that a repair turns it over, and each ignored test beside it is the
//! law the repair must meet. `1190/turn-equivalence` is not `holds` while either stands:
//! the two ignored laws are the row's command, and fail.
use super::*;

/// An eager list (`virtualized=false`) with an authored view that holds nothing as its
/// direct child, after a text. The core admits the plan whole: admission asks the literal
/// `true` of a windowed list and lets `false` pass as no option.
pub(super) fn eager() -> Subject {
    let source = "component App\n  view\n    column\n      list virtualized=false\n        text \"row\"\n        view\n";
    let plan = contract::compile(source).unwrap_or_else(|e| panic!("{e:?}"));
    Subject::of(
        "an eager list that holds an empty view",
        Plan::decode(&plan.encode()).unwrap(),
    )
}

/// The eager list's plan, and the first differing turn where neither engine states the
/// place of its empty view, with what the first turn counts as placed.
fn unplaced_under_an_eager_list() -> (Option<(String, String)>, [usize; 4]) {
    let subject = eager();
    let view = subject.plan.nodes.len() as u32 - 1;
    let sound = turns::run(&subject.plan, "schedule", &[], &|core| core, &|interim| {
        interim
    });
    let differing = |turn: &turns::Judged| matches!(turn.class, Class::Differs(_));
    assert!(!sound.judged.iter().any(differing), "without a seed");
    // Stated, the view is one more node placed alike and no gap is read.
    let stated = sound.judged[0].placed;
    assert_eq!(stated[1..], [0; 3], "without a seed: {stated:?}");
    let fired = Rc::new(Cell::new(0));
    let omitted = Defect::Unplaced([view, view]);
    let core = |core| Seeded::new(core, omitted, fired.clone());
    let beside = |interim| Seeded::new(interim, omitted, fired.clone());
    let seeded = turns::run(&subject.plan, "schedule", &[], &core, &beside);
    assert!(fired.get() >= 2, "each engine placed the view");
    let placed = seeded.judged[0].placed;
    assert_eq!(placed[0] + 1, stated[0], "the view alone is omitted");
    let found = seeded.judged.into_iter().find_map(|turn| match turn.class {
        Class::Differs(detail) => Some((turn.step, detail)),
        _ => None,
    });
    (found, placed)
}

/// The law (LLP 1190 C10): a node neither engine places passes only as the row holder or
/// the gap of a windowed list, which is a list whose `virtualized` is the literal `true`.
/// An authored view both engines omit under an eager list differs in the turn that
/// mounts it.
#[test]
fn an_authored_view_neither_engine_places_under_an_eager_list_differs() {
    let (found, placed) = unplaced_under_an_eager_list();
    let (step, detail) = found.expect("an authored view neither engine places read as a gap");
    assert!(
        step.contains("Open") && detail.contains("placed by neither engine"),
        "{step}: {detail}"
    );
    assert_eq!(placed[1..], [0; 3], "no gap is read: {placed:?}");
    println!(
        "seed Unplaced\tan eager list's empty view\t{step}\t{}",
        clip(&detail)
    );
}

/// The site of the plan's list whose test identifier is `name`, read of the plan by
/// another way than the comparison's predicate.
fn list_named(plan: &Plan, name: &str) -> u32 {
    let named = |id| {
        let value = exact_core_plan::literal_value(plan, &plan.binding(id));
        value.is_some_and(|value| value.is_str() && value.text() == name)
    };
    let list = exact_scene_schema::NodeType::List as u8;
    let is = |site: &u32| {
        let node = plan.node(exact_plan::NodesId(*site));
        node.node_type == list && node.bindings.iter().any(named)
    };
    let found = (0..plan.nodes.len() as u32).find(is);
    found.unwrap_or_else(|| panic!("no list named {name:?}"))
}

/// A plan of two lists, each written as its form says, with padding on the list numbered
/// `padded`: what admission holds of that site and what the comparison selects.
fn two_lists(forms: [(&str, bool); 2], padded: usize) {
    let list = |at: usize, name: &str| {
        let pad = if at == padded { "padding-top=8 " } else { "" };
        format!(
            "      list {}{pad}height=96 width=160 testId=\"{name}\"\n        for i in range(8) key=i\n          text \"row\" height=24\n",
            forms[at].0
        )
    };
    let lists = list(0, "first") + &list(1, "second");
    let source = format!("component App\n  view\n    column\n{lists}");
    let plan = contract::compile(&source).unwrap_or_else(|e| panic!("{e:?}"));
    let plan = Plan::decode(&plan.encode()).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    let refused = format!("{missing:?}").contains("list.window-insets");
    let written = forms.map(|(_, windowed)| windowed);
    assert_eq!(refused, written[padded], "admission on {lists}{missing:?}");
    let sites = [list_named(&plan, "first"), list_named(&plan, "second")];
    let held = super::windowed(&plan);
    assert_eq!(
        held.contains(&sites[padded]),
        refused,
        "the comparison selects the site of the padded list where admission holds it as windowed:\n{lists}"
    );
    let windowed = sites
        .into_iter()
        .zip(written)
        .filter(|(_, written)| *written);
    let windowed: std::collections::BTreeSet<u32> = windowed.map(|(site, _)| site).collect();
    assert_eq!(
        held, windowed,
        "the comparison selects the sites of\n{lists}"
    );
}

/// The comparison takes a list for windowed exactly where admission holds it so, site by
/// site. What admission holds of one site shows in what it refuses there: padding is
/// refused, as `list.window-insets`, on a list admission holds as windowed, and stands on
/// any other. A plan of two lists writes each list each way an admitted list can (the
/// option `true`, the option `false`, and no option) and pads one of the two: admission
/// refuses the padding exactly where the comparison selects the padded list's site, and
/// the comparison selects the sites of the lists written `true` and no other.
#[test]
fn a_list_is_windowed_where_admission_holds_it_so() {
    let forms = [
        ("virtualized=true ", true),
        ("virtualized=false ", false),
        ("", false),
    ];
    for first in forms {
        for second in forms {
            two_lists([first, second], 0);
            two_lists([first, second], 1);
        }
    }
}

/// `web-fixture/form/items/app`, whose rows `Orders` and `Returns` each hold one text of
/// one site, through the five schedules every plan runs: read as it is, and with a core
/// that states the `Orders` text at the `Returns` place as well as its own, the claim that
/// conflicts before its own place or `after` it.
fn stated_twice(after: bool) -> (Reading, Reading) {
    let subjects = turns::subjects();
    let name = "web-fixture/form/items/app";
    let subject = subjects.iter().find(|s| s.name == name).unwrap();
    let quick = Draws {
        drawn: 0,
        body: 0,
        length: 0,
    };
    let sound = turns::read(subject, &|core| core, quick);
    assert!(sound.findings.is_empty(), "{name} without a seed");
    let fired = Rc::new(Cell::new(0));
    let twice = Defect::Twice(["s:Orders", "s:Returns"], after);
    let seeded = turns::read(
        subject,
        &|core| Seeded::new(core, twice, fired.clone()),
        quick,
    );
    assert!(fired.get() > 0, "the core stated the node once");
    (sound, seeded)
}

/// The turns and checkpoints of a reading that differ.
fn differing(r: &Reading) -> usize {
    r.differing + r.checkpoints[4]
}

/// The law (LLP 1190 C10): a place is the engine's whole answer at the revision examined,
/// and one live node stated at two places is a difference of the turn that states them,
/// in whichever order the engine states them: the turn names the node with both places,
/// in the order stated.
#[test]
fn a_node_an_engine_states_at_two_places_differs() {
    let (orders, returns) = ("in rows [\"s:Orders\"]", "in rows [\"s:Returns\"]");
    for after in [false, true] {
        let (_, seeded) = stated_twice(after);
        assert_eq!(
            differing(&seeded),
            seeded.schedules,
            "a node stated at two places read as agreeing (its own place stated last: {})",
            !after
        );
        let fields: Vec<&String> = seeded.findings.keys().collect();
        assert_eq!(fields, ["place of node"], "the node of two places is named");
        for finding in seeded.findings.values() {
            let (step, detail) = (&finding.step, &finding.detail);
            assert!(step.contains("Open"), "the turn that states them: {step}");
            let (first, second) = if after {
                (orders, returns)
            } else {
                (returns, orders)
            };
            let both = format!("{first} and site");
            assert!(
                detail.contains(&both)
                    && detail.contains(", interim site")
                    && detail.ends_with(orders),
                "both places, in the order stated, beside the current engine's one: {detail}"
            );
            assert!(detail.contains(second), "{detail}");
            println!(
                "seed Twice\tits own place stated last: {}\t{} of {} schedules differ\t{step}\t{}",
                !after,
                differing(&seeded),
                seeded.schedules,
                clip(detail)
            );
        }
    }
}

/// One turn as a reading counts it: its step, its class, the nodes it read and the points
/// at which a tap selects unlike.
type Read = (String, Class, [usize; 4], [usize; 4]);

/// The two test identifiers of `web-fixture/delivery-turn/app` that name the texts a
/// detail mounts.
const FOUND: [&str; 2] = ["status", "answer"];

/// `web-fixture/delivery-turn/app` through its `held:filled-first` schedule, as the
/// reading runs it: the host presents the revision a press publishes and opens `/detail`
/// before it acknowledges it, so the engine resolves `status` and `answer` to two texts
/// it has mounted and its host has not been shown. Every turn as it read, and the steps
/// at which the defect counted by `fired` acted.
fn found_before_publication<A: Engine + Deadlines + Calls + Placed>(
    wrap: &dyn Fn(CoreEngine) -> A,
    fired: &Cell<usize>,
) -> (Vec<Read>, Vec<String>) {
    let subjects = turns::subjects();
    let name = "web-fixture/delivery-turn/app";
    let subject = subjects.iter().find(|s| s.name == name).unwrap();
    let (schedule, steps) = (turns::matrix(subject).into_iter())
        .find(|(schedule, _)| schedule == "held:filled-first")
        .expect("the schedule of the reading");
    let beside = |interim| interim;
    let mut pair = turns::Pair::boot(&subject.plan, &schedule, wrap, &beside, &[], steps.first());
    let mut acted = Vec::new();
    let mut note = |step: String, before: usize| {
        if fired.get() > before {
            acted.push(step);
        }
        fired.get()
    };
    let mut before = note("boot".into(), 0);
    for (at, step) in steps.iter().enumerate() {
        pair.step(at, step);
        before = note(turns::spelt(std::slice::from_ref(step)), before);
    }
    pair.settle(steps.len() - 1);
    note("settle".into(), before);
    let read = |turn: turns::Judged| (turn.step, turn.class, turn.placed, turn.hits);
    (pair.judged.into_iter().map(read).collect(), acted)
}

/// The same schedule beside a core that answers the two lookups as `exchanged` says
/// while it has published neither node (`Defect::Unseen`), and as the core is.
fn found_as_one(exchanged: bool) -> (Vec<Read>, Vec<Read>) {
    let (sound, _) = found_before_publication(&|core| core, &Cell::new(0));
    let differing = |turn: &Read| matches!(turn.1, Class::Differs(_) | Class::Unjudged(_));
    assert!(!sound.iter().any(differing), "without a seed");
    let fired = Rc::new(Cell::new(0));
    let defect = Defect::Unseen(FOUND, exchanged);
    let core = |core| Seeded::new(core, defect, fired.clone());
    let (seeded, acted) = found_before_publication(&core, &fired);
    // The engine resolves both identifiers to nodes its host has not been shown on the
    // held turn, and on no other.
    assert_eq!(acted, ["Open(\"/detail\")"], "where the defect acted");
    (sound, seeded)
}

/// A KNOWN LIMIT, kept so that the law below stays the failure it records and its repair
/// has a test to turn over. Each assertion is today's outcome. A host reads the node
/// `Find` resolves by the name of the handle its scene holds for the id, and an id no
/// scene has shown by no name. So two distinct nodes an engine resolves before its host
/// is shown either read as one: a core that answers both lookups with one unseen node,
/// and one that answers each with the other's, agree on every turn of the schedule, with
/// every count as it was.
#[test]
fn known_limit_two_nodes_found_before_their_publication_read_as_one() {
    for exchanged in [false, true] {
        let (sound, seeded) = found_as_one(exchanged);
        assert_eq!(
            seeded, sound,
            "a turn or a count moved (exchanged: {exchanged}): the limit is repaired"
        );
        println!(
            "known limit\ttwo nodes found before their publication, answered {}, agree in {} of {} turns, each count as it was",
            if exchanged { "crosswise" } else { "as one node" },
            seeded.len(),
            sound.len()
        );
    }
}

/// The law (LLP 1190 C10, clause 1: the whole answer to each authored string asked as a
/// test identifier): two nodes an engine resolves before its host is shown either keep
/// distinct names, each bound to the node later published under its id. A core that
/// answers both lookups with one unseen node differs in the held turn, by the lookup;
/// one that answers each with the other's node differs by the node a name is bound to.
#[test]
#[ignore = "awaited: a node `Find` resolves before its host is shown it is read by no name, so two such nodes read as one and neither is held to its later publication"]
fn nodes_found_before_their_publication_keep_distinct_names() {
    for exchanged in [false, true] {
        let (_, seeded) = found_as_one(exchanged);
        let found = seeded.into_iter().find_map(|turn| match turn.1 {
            Class::Differs(detail) => Some((turn.0, detail)),
            _ => None,
        });
        let (step, detail) = found.unwrap_or_else(|| {
            panic!("two nodes found before their publication read as one (exchanged: {exchanged})")
        });
        assert!(
            exchanged || (step.contains("Open(\"/detail\")") && detail.contains("Find")),
            "the held turn, by the lookup: {step}: {detail}"
        );
    }
}

/// A windowed list of one row, whose window holds it with no gap: the list, the holder of
/// its row, the row's view and the view's text, one under the other. And a reader's
/// defect on it (`Defect::Shifted`): the list stated at the view's place, the holder at
/// the list's, and the view at none; the text stays where it is.
fn one_row() -> (Subject, Defect) {
    let source = "component App\n  view\n    list appearance=\"none\" virtualized=true estimated-item-height=24 height=96 width=160 testId=\"list\"\n      for i in range(1) key=i\n        view height=24\n          text \"row\"\n";
    let plan = contract::compile(source).unwrap_or_else(|e| panic!("{e:?}"));
    let subject = Subject::of(
        "a windowed list of one row",
        Plan::decode(&plan.encode()).unwrap(),
    );
    let list = list_named(&subject.plan, "list");
    assert_eq!(super::windowed(&subject.plan), [list].into(), "the list");
    let view = subject.plan.nodes.len() as u32 - 2;
    let row = subject.plan.node(exact_plan::NodesId(view));
    assert_eq!(
        row.node_type,
        exact_scene_schema::NodeType::View as u8,
        "the row"
    );
    (subject, Defect::Shifted([list, view]))
}

/// The engine numbered `engine` by itself at the list of one row, as it is and behind the
/// reader that shifts three places: what each reading of the reader alone holds.
fn shifted_alone(engine: usize) -> (scene::Alone, scene::Alone) {
    let (subject, shifted) = one_row();
    let (sound, _) = readers::read(engine, &subject.plan, None);
    assert!(sound.broken.is_empty(), "without a seed: {sound:?}");
    assert_eq!([sound.holders, sound.gaps], [sound.answers, 0], "{sound:?}");
    let (seeded, fired) = readers::read(engine, &subject.plan, Some(shifted));
    assert_eq!(fired, seeded.answers, "the defect acted in every answer");
    (sound, seeded)
}

/// A KNOWN LIMIT, kept so that the law below stays the failure it records and its repair
/// has a test to turn over. Each assertion is today's outcome. A reader's own test learns
/// which node is a windowed list from the place that reader states for it, and which
/// child is a row's holder from the rows that reader states for the child's children. So
/// a reader that states the list at the view's place, the holder at the list's and the
/// view at none passes its own test on each engine, every count as it was: the holder is
/// read as the list, the view as its row's holder, and the list as an authored node. Two
/// readers that do so pass the paired verdict, every count as it was.
#[test]
fn known_limit_a_reader_that_shifts_a_list_its_holder_and_a_view_passes_alone() {
    for engine in 0..2 {
        let (sound, seeded) = shifted_alone(engine);
        assert!(
            seeded.broken.is_empty(),
            "the reader is refused on engine {engine}: the limit is repaired: {:?}",
            seeded.broken
        );
        let counts = |read: &scene::Alone| [read.answers, read.placed, read.holders, read.gaps];
        assert_eq!(counts(&seeded), counts(&sound), "a count moved");
        println!(
            "known limit\ta reader that shifts a list, its holder and a view passes alone on engine {engine}\t{:?}",
            counts(&seeded)
        );
    }
    let (subject, shifted) = one_row();
    let read = |turn: turns::Judged| (turn.class, turn.placed);
    let as_it_is = turns::run(&subject.plan, "schedule", &[], &|core| core, &|interim| {
        interim
    });
    let sound: Vec<_> = as_it_is.judged.into_iter().map(read).collect();
    let fired = Rc::new(Cell::new(0));
    let core = |core| Seeded::new(core, shifted, fired.clone());
    let beside = |interim| Seeded::new(interim, shifted, fired.clone());
    let both = turns::run(&subject.plan, "schedule", &[], &core, &beside);
    let seeded: Vec<_> = both.judged.into_iter().map(read).collect();
    assert!(fired.get() >= 2, "each reader shifted the three");
    let differing = |turn: &(Class, [usize; 4])| matches!(turn.0, Class::Differs(_));
    assert!(!sound.iter().any(differing), "without a seed");
    assert_eq!(
        seeded, sound,
        "the paired verdict moved: the limit is repaired"
    );
    println!(
        "known limit\ttwo readers that shift a list, its holder and a view agree in {} of {} turns\t{:?}",
        seeded.len(),
        sound.len(),
        seeded[0].1
    );
}

/// The law (LLP 1190 C10): which node is a windowed list's row holder or gap is decided
/// from what the engine itself holds of who owns the node, and not from the places its
/// reader states. A reader that states the list at the view's place, the holder at the
/// list's and the view at none is refused on each engine by itself.
#[test]
#[ignore = "awaited: a reader's own test learns the windowed list and its row holders from the places that reader states, so a reader that shifts a list, its holder and a view passes it"]
fn a_reader_that_shifts_a_list_its_holder_and_a_view_is_refused_alone() {
    for engine in 0..2 {
        let (_, seeded) = shifted_alone(engine);
        assert!(
            !seeded.broken.is_empty(),
            "a reader that shifts a list, its holder and a view passes alone on engine {engine}: {seeded:?}"
        );
    }
}
