//! Each engine's reader of places, held by a test of its own engine (LLP 1190 C10). The
//! comparison of two engines trusts what each states of its nodes' places, so each reader
//! answers to its own engine's scene and the plan, and to nothing of the other engine's
//! (`scene::Alone`): a node that comes from a site is placed exactly once, no place holds
//! two live nodes, and a node with no place is a windowed list's row holder or gap and
//! nothing else is.
//!
//! Each engine has one test. It holds the reader over every plan the core admits whole,
//! at every answer the reading takes: the reading's one execution runs both engines, and
//! the test reads its own engine's answers there. It then refuses three readers with one
//! defect each, on that engine run by itself, with no other engine in the run. Which node
//! is a windowed list's row holder or gap comes from what the engine itself holds of who
//! owns it, not from the reader's claims (`limits`).
use super::*;

/// The engines, as `Reading::readers` orders them.
const ENGINES: [&str; 2] = ["the core", "the current engine"];

/// The recorded reading of each reader alone, the core's and then the current engine's:
/// the answers read, the nodes placed once, and the row holders and the gaps of a
/// windowed list, which have no place.
const ALONE: [[usize; 4]; 2] = [[25_491, 2_518_955, 210, 0]; 2];

/// One engine by itself at a plan, and no other: the plan opened, the offer narrowed and
/// widened again, each revision applied by the engine's own host. What its reader's
/// answers hold alone.
fn by_itself<E: Engine + Deadlines + Placed>(engine: E, plan: &Plan) -> scene::Alone {
    let mut host = Host::new(engine, plan);
    host.engine.open("/").expect("an admitted plan opens");
    host.receive().expect("the first revision applies");
    for width in [200., VIEWPORT.width] {
        host.engine.resize(Viewport { width, ..VIEWPORT });
        host.receive().expect("a resized revision applies");
    }
    host.alone
}

/// The engine numbered `engine` by itself at a plan: as it is, or behind a double that
/// changes what its reader states as `seed` says. How many times the defect acted.
pub(super) fn read(engine: usize, plan: &Plan, seed: Option<Defect>) -> (scene::Alone, usize) {
    let fired = Rc::new(Cell::new(0));
    let core = || CoreEngine::new(plan, 7, measured()).expect("an admitted plan constructs");
    let interim = || reference_host(plan).unwrap().engine;
    let alone = match (engine, seed) {
        (0, None) => by_itself(core(), plan),
        (0, Some(defect)) => by_itself(Seeded::new(core(), defect, fired.clone()), plan),
        (_, None) => by_itself(interim(), plan),
        (_, Some(defect)) => by_itself(Seeded::new(interim(), defect, fired.clone()), plan),
    };
    (alone, fired.get())
}

/// A windowed list of forty rows in a window that shows four, so that its children are
/// the holders of the rows in the window and a gap where the others would stand.
fn windowed() -> Subject {
    let source = "component App\n  view\n    list listStyle=\"none\" virtualized=true estimated-item-height=24 height=96 width=160 testId=\"list\"\n      for i in range(40) key=i\n        view height=24\n          text \"row\"\n";
    let plan = contract::compile(source).unwrap_or_else(|e| panic!("{e:?}"));
    Subject::of("a windowed list", Plan::decode(&plan.encode()).unwrap())
}

/// One engine's reader, alone.
fn reader_alone(engine: usize) {
    let name = ENGINES[engine];
    // Over every plan the core admits whole, at every answer the reading takes.
    let (mut total, mut problems) = (scene::Alone::default(), Vec::new());
    for (plan, reading) in read_whole() {
        let alone = &reading.readers[engine];
        if alone.answers == 0 || alone.placed == 0 {
            problems.push(format!("{plan}: no answer of {name} was read"));
        }
        total.add(plan, alone.clone());
    }
    let counts = [total.answers, total.placed, total.holders, total.gaps];
    println!(
        "reader alone\t{name}\t{} answers\t{} nodes placed once\t{} row holders and {} gaps of a windowed list, with no place\t{} breaches",
        total.answers, total.placed, total.holders, total.gaps, total.broken.len()
    );
    problems.extend(total.broken);
    if counts != ALONE[engine] {
        problems.push(format!(
            "{name} read {counts:?}, recorded {:?}",
            ALONE[engine]
        ));
    }

    // The three defects of a reader, each on this engine by itself. The plan, the defect,
    // and what the reading of the reader alone says of it; the same plan read without the
    // defect breaks nothing.
    let subjects = turns::subjects();
    let items = subjects
        .iter()
        .find(|s| s.name == "web-fixture/form/items/app");
    let (eager, list) = (limits::eager(), windowed());
    let view = eager.plan.nodes.len() as u32 - 1;
    let site = *super::windowed(&list.plan)
        .first()
        .expect("a windowed list");
    let twice = ["s:Orders", "s:Returns"];
    let seeds = [
        // An authored node the reader omits.
        (
            &eager,
            Defect::Unplaced([view, view]),
            vec!["has no place and is no row holder or gap of a windowed list"],
        ),
        // A node stated twice: at another node's place and at its own, in either order.
        (
            items.unwrap(),
            Defect::Twice(twice, false),
            vec!["is placed 2 times: at site", "holds 2 live nodes"],
        ),
        (
            items.unwrap(),
            Defect::Twice(twice, true),
            vec!["is placed 2 times: at site", "holds 2 live nodes"],
        ),
        // A holder, and a gap, that the reader places.
        (
            &list,
            Defect::Holders(site),
            vec![
                "is the holder of row",
                "is gap 1 of the list at",
                "which comes from no site, and is placed at site",
            ],
        ),
    ];
    for (subject, defect, expected) in seeds {
        let (sound, _) = read(engine, &subject.plan, None);
        if !sound.broken.is_empty() || sound.placed == 0 {
            let plan = &subject.name;
            problems.push(format!("{name} on {plan} without a seed: {sound:?}"));
        }
        let (seeded, fired) = read(engine, &subject.plan, Some(defect));
        println!(
            "seed {defect:?}\t{name} by itself\t{}\t{} breaches\t{}",
            subject.name,
            seeded.broken.len(),
            seeded.broken.first().map_or("none", |line| line)
        );
        let told = |expected: &&str| seeded.broken.iter().any(|line| line.contains(*expected));
        if fired == 0 || !expected.iter().all(told) {
            problems.push(format!(
                "{defect:?} in {name} on {}: acted {fired} times, read {:?}",
                subject.name, seeded.broken
            ));
        }
    }
    // The windowed list holds both kinds of node that come from no site.
    let (sound, _) = read(engine, &list.plan, None);
    if sound.holders == 0 || sound.gaps == 0 {
        problems.push(format!("{name} on a windowed list: {sound:?}"));
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// The core's reader, alone: every live node of a site placed once, no place of two live
/// nodes, and no node without a place but a windowed list's row holder or gap, over every
/// answer of the reading; and a core whose reader omits an authored node, states a node
/// twice or places a holder is refused, with no other engine in the reading.
#[test]
fn the_cores_reader_places_each_node_of_a_site_once_and_no_other() {
    reader_alone(0);
}

/// The same of the current engine's reader, alone.
#[test]
fn the_current_engines_reader_places_each_node_of_a_site_once_and_no_other() {
    reader_alone(1);
}
