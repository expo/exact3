//! The routes table's verb sequences (`route/tests/corpus.json`) as programs: each table a
//! routes block, each verb an action that assigns the router, its argument typed into the
//! verb's field, the launch a cold open, and each query name the locations carry read once,
//! which declares it. They run through both engines, and through a core session against the
//! route verbs and the location table.
use super::*;
use exact_core_eval::routes::Routes;
use exact_route::{Router, Table};

#[derive(serde::Deserialize)]
struct Corpus {
    tables: BTreeMap<String, Table>,
    sequences: Vec<Sequence>,
}
#[derive(serde::Deserialize)]
struct Sequence {
    name: String,
    table: String,
    steps: Vec<Verb>,
}
#[derive(serde::Deserialize)]
struct Verb {
    verb: String,
    arg: Option<String>,
    expected: Router,
}

const VERBS: [&str; 5] = ["open", "push", "replace", "select", "go"];

fn corpus() -> Corpus {
    serde_json::from_str(include_str!("../../../../route/tests/corpus.json")).unwrap()
}

fn rows(table: &Table, parent: Option<usize>, depth: usize, out: &mut String) {
    for (i, r) in table.routes.iter().enumerate() {
        if r.parent != parent || (r.notfound && depth > 0) {
            continue;
        }
        let indent = "  ".repeat(depth + 1);
        if r.notfound {
            writeln!(out, "{indent}notfound").unwrap();
            continue;
        }
        let tab = if r.tab { "tab " } else { "" };
        writeln!(out, "{indent}{tab}{} \"{}\"", r.name, r.pattern).unwrap();
        rows(table, Some(i), depth + 1, out);
    }
}

/// The program for one table and the locations its sequence names.
fn program(table: &Table, steps: &[Verb]) -> String {
    let mut out = String::from("routes nav\n");
    rows(table, None, 0, &mut out);
    out.push_str("\ncomponent App\n");
    for verb in VERBS {
        writeln!(
            out,
            "  action {verb}(location: string)\n    nav = {verb}(nav, location)"
        )
        .unwrap();
    }
    out.push_str("  action back\n    nav = back(nav)\n  view\n    column\n      text top(nav).url testId=\"url\"\n      text nav.tab testId=\"tab\"\n      for e in stack(nav) key=e.id\n        text `${e.id} ${e.url}`\n      button \"back\" press=back testId=\"back\"\n");
    for verb in VERBS {
        writeln!(out, "      text \"{verb}\" input={verb} testId=\"{verb}\"").unwrap();
    }
    let mut queries = std::collections::BTreeSet::new();
    for step in steps {
        let query = (step.arg.as_deref()).and_then(|a| a.split('#').next()?.split_once('?'));
        for pair in query.map_or("", |q| q.1).split('&') {
            let name = pair.split('=').next().unwrap_or("");
            if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric()) {
                queries.insert(name);
            }
        }
    }
    for name in queries {
        writeln!(out, "      text searchParam(top(nav), \"{name}\")").unwrap();
    }
    out
}

/// The table without the rows whose literal the location table refuses (one that is not
/// lowercase ASCII), which refuse the whole table in both engines; `None` when it has none.
fn reduced(table: &Table) -> Option<Table> {
    let kept: Vec<_> = (table.routes.iter())
        .map(|r| {
            r.notfound
                || (r.pattern.split('/'))
                    .all(|p| p.starts_with(':') || p.bytes().all(|b| b.is_ascii_lowercase()))
        })
        .collect();
    if kept.iter().all(|k| *k) {
        return None;
    }
    let at: Vec<usize> = (0..kept.len())
        .map(|i| kept[..i].iter().filter(|k| **k).count())
        .collect();
    let routes = (table.routes.iter().zip(&kept))
        .filter(|(_, k)| **k)
        .map(|(r, _)| exact_route::Route {
            parent: r.parent.map(|p| at[p]),
            ..r.clone()
        })
        .collect();
    Some(Table { routes })
}

/// Each sequence with its table, and again with the reduced table where there is one.
fn sequences(corpus: &Corpus) -> Vec<(String, Table, &Sequence)> {
    let mut out = Vec::new();
    for sequence in &corpus.sequences {
        let table = &corpus.tables[&sequence.table];
        out.push((sequence.name.clone(), table.clone(), sequence));
        if let Some(reduced) = reduced(table) {
            let name = format!("{} (without refused rows)", sequence.name);
            out.push((name, reduced, sequence));
        }
    }
    out
}

#[test]
fn the_routes_table_sequences_agree_with_the_current_engine() {
    let corpus = corpus();
    let (mut failures, mut lines, mut numbered) = (Vec::new(), Vec::new(), Vec::new());
    let (mut total, mut refused, mut accepted) = (0, 0, 0);
    for (name, table, sequence) in sequences(&corpus) {
        let source = program(&table, &sequence.steps);
        let verbs: Vec<_> = (sequence.steps.iter())
            .map(|s| match s.verb.as_str() {
                "launch" => Step::Open(s.arg.clone().unwrap()),
                _ => Step::Verb(s.verb.clone(), s.arg.clone()),
            })
            .collect();
        // Launched at the root too, since a launch spelling the table refuses opens nothing.
        let mut rooted = verbs.clone();
        rooted[0] = Step::Open("/".into());
        for (name, steps) in [(format!("{name} from /"), rooted), (name, verbs)] {
            let drawn = Drawn {
                source: source.clone(),
                steps,
            };
            let compared = run(&drawn).unwrap_or_else(|| panic!("{name} is refused at admission"));
            total += drawn.steps.len();
            refused += compared.refused;
            accepted += compared.accepted;
            lines.push(format!(
                "{name}: {} of {}",
                compared.accepted,
                drawn.steps.len()
            ));
            if let Some(fact) = compared.facts {
                failures.push(format!("{name}: {fact}"));
            }
            // Every difference is judged; a node's generation alone only where it is
            // pinned, at that checkpoint.
            for (step, kind, detail) in &compared.run.every {
                let at = step.split(' ').next().and_then(|i| i.parse::<usize>().ok());
                match (*kind, at) {
                    ("other", Some(at)) if numbering(detail) => numbered.push((name.clone(), at)),
                    ("summed" | "geometry", _) => {}
                    _ => failures.push(format!("{name}: scene {step}\t{kind}\t{detail}")),
                }
            }
        }
    }
    numbered.dedup();
    println!("{}", lines.join("\n"));
    println!("{total} steps, {accepted} accepted and {refused} refused at commit by both");
    println!("numbered apart: {numbered:?}");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!((total, accepted, refused), (218, 107, 22));
    let pinned: Vec<_> = (NUMBERED.iter())
        .flat_map(|(name, steps)| {
            steps
                .iter()
                .map(move |at| (format!("{INTERVIEW}{name}"), *at))
        })
        .collect();
    assert_eq!(
        numbered, pinned,
        "the checkpoints whose node numbering differs"
    );
}

const INTERVIEW: &str = "interview retained tabs, repeated visits, and deep links";

/// The corpus checkpoints, by sequence and step, whose node numbering differs: from the
/// `go` that reopens a draft, in both launches of one sequence.
const NUMBERED: &[(&str, &[usize])] = &[
    (" from /", &[11, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24]),
    ("", &[11, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24]),
];

/// The router a verb leaves, by the route crate.
fn verb(table: &Table, r: Router, verb: &str, arg: Option<&str>) -> Router {
    let arg = arg.unwrap_or_default();
    match verb {
        "open" => exact_route::open(table, r, arg).0,
        "push" => exact_route::push(table, r, arg).0,
        "replace" => exact_route::replace(table, r, arg).0,
        "back" => exact_route::back(table, r).0,
        "select" => exact_route::select(table, r, arg).0,
        "go" => exact_route::go(table, r, arg).0,
        _ => unreachable!("{verb}"),
    }
}

/// Whether the location table spells a router's top, by the table alone.
fn spelled(plan: &Plan, router: &Router) -> bool {
    let top = exact_route::top(router);
    top.is_some_and(|top| exact_engine_host::canonical_url(plan, Some(&top.location())).is_ok())
}

/// Through a core session that runs the route link an engine's session runs, each verb
/// leaves the router the route crate's verb leaves, unless the location table refuses that
/// router's top, when the turn is refused and the router stays, or the launch boots
/// nothing; while no step has been refused, every value is the corpus's.
#[test]
fn the_routes_table_sequences_hold_on_a_core_session() {
    let corpus = corpus();
    let links = exact_core_plan::Links {
        routes: Some(exact_core_engine::session_routes(exact_core_plan::ROUTES)),
        ..exact_core_link::DYNAMIC.in_column(exact_core_plan::StyleColumn::Web)
    };
    let (mut failures, mut steps, mut equal, mut refused) = (Vec::new(), 0, 0, 0);
    for (name, table, sequence) in sequences(&corpus) {
        let plan = contract::compile(&program(&table, &sequence.steps)).unwrap();
        if exact_engine_host::canonical_url(&plan, None).is_err() {
            continue;
        }
        let routes = Routes::new(&plan).unwrap();
        let slot = plan.router.unwrap();
        let space = exact_core::layout_seam::Constraints::new(320 * 64, 640 * 64);
        let mut session = None;
        let mut in_step = true;
        for (i, step) in sequence.steps.iter().enumerate() {
            steps += 1;
            let arg = step.arg.as_deref();
            let read = |s: &exact_core_plan::Session<'_>| routes.router(s.slot(slot)?);
            let expected = if step.verb == "launch" {
                let launched = Router::launch(&table, arg.unwrap());
                let launched = match launched {
                    (r, None) => r,
                    (_, Some(_)) => Router::launch(&table, "/").0,
                };
                // The first open asks the route link, so a launch whose top the table
                // does not spell boots nothing and leaves the sequence no session.
                match exact_core_plan::boot_selected(&plan, 1, space, arg.unwrap(), 0., links) {
                    Ok(s) => session = Some(s),
                    Err(_) if !spelled(&plan, &launched) => {
                        refused += 1;
                        break;
                    }
                    Err(e) => {
                        failures.push(format!("{name} step {i}: launch refused: {e}"));
                        break;
                    }
                }
                launched
            } else {
                let s = session.as_mut().unwrap();
                let before = read(s).unwrap();
                let next = verb(&table, before.clone(), &step.verb, arg);
                let index = VERBS.iter().position(|v| *v == step.verb);
                let id = exact_plan::ActionsId(index.unwrap_or(VERBS.len()) as u32);
                let args: Vec<_> = arg.map(exact_plan::Value::str).into_iter().collect();
                match s.action(id, &args) {
                    Ok(()) => next,
                    Err(_) if !spelled(&plan, &next) => {
                        refused += 1;
                        before
                    }
                    Err(e) => {
                        failures.push(format!("{name} step {i}: refused {e:?}"));
                        before
                    }
                }
            };
            let router = read(session.as_ref().unwrap());
            if router.as_ref() != Some(&expected) {
                failures.push(format!("{name} step {i}: {router:?} != {expected:?}"));
            }
            in_step &= router.as_ref() == Some(&step.expected);
            equal += usize::from(in_step);
        }
    }
    println!("{steps} steps, {equal} equal to the corpus, {refused} refused by the location table");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(equal > 0 && refused > 0, "{equal} equal, {refused} refused");
}
