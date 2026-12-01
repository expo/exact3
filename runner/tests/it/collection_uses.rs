//! A collection plan's uses read every code unit it runs (LLP 1047 D2): a
//! write's argument is named by the collection's site, not by a plan table,
//! and a call there selects what the same call in an action selects.

use exact_plan::{collection::CollectionPlan, Code, Plan};
use exact_runner::uses::{uses_units, Units};
use exact_runner::{uses, Capability, RunnerLinks, Uses};
use std::cell::Cell;

const ROW: &str = "shape Note\n  id: string\n  title: string\ncollection notes: Note key id origin\n  order (id)\n";
const LIST: &str = "      list virtualized=true height=384 estimated-item-height=48\n        for row in notes\n          row height=48\n            text row.title\n";

/// An app whose only code beyond its list is `writes`, one action each.
fn collection_app(writes: &[String]) -> String {
    let mut src = format!("{ROW}component Notes\n  state n = 3\n  state s = \"box\"\n");
    for (i, write) in writes.iter().enumerate() {
        src += &format!("  action go{i}\n    write {write}\n");
    }
    src += "  view\n    column id=\"box\"\n";
    for i in 0..writes.len() {
        src += &format!("      button \"Go\" press=go{i}\n");
    }
    src + LIST
}

fn lowered(src: &str) -> Result<CollectionPlan, String> {
    let file = contract_syntax::parse(src).map_err(|e| format!("{e:?}"))?;
    let checked =
        contract_types::check(&file, contract_lower::tags::style).map_err(|e| format!("{e:?}"))?;
    let analysis = contract_analyze::check(&checked).map_err(|e| format!("{e:?}"))?;
    match contract_lower::lower_with_collection_port(&checked, &analysis, None) {
        Ok(contract_lower::LoweredPlan::Collection(plan, _)) => Ok(plan),
        Ok(_) => Err("no collection plan".into()),
        Err(e) => Err(format!("{e:?}")),
    }
}

/// What a target reads to link a collection plan: its uses, and the
/// optional links a stdlib call selects.
type Reading = fn(&CollectionPlan) -> (Uses, bool, bool);

fn honest(plan: &CollectionPlan) -> (Uses, bool, bool) {
    let links = RunnerLinks::required_units(plan);
    (
        uses_units(plan),
        links.format.is_some(),
        links.geometry.is_some(),
    )
}

/// The defect, kept as the seed: the inner plan alone, whose tables name
/// no write argument.
fn inner_only(plan: &CollectionPlan) -> (Uses, bool, bool) {
    let links = RunnerLinks::required(plan.plan());
    (
        uses(plan.plan()),
        links.format.is_some(),
        links.geometry.is_some(),
    )
}

/// Each capability's only use, at each place a write takes an expression:
/// what it is missing from, one line per case.
fn missed(reading: Reading) -> Vec<String> {
    let reads = [
        (Capability::Geometry, "frame(\"box\").width.toString()"),
        (Capability::Format, "formatNumber(n, \"compact\")"),
        (Capability::TextTransform, "s.toLowerCase()"),
    ];
    let mut missed = Vec::new();
    for (capability, read) in reads {
        for (place, write) in [
            ("add", format!("notes.add(Note(title={read}))")),
            ("put", format!("notes.put(Note(id=\"k\", title={read}))")),
            ("set key", format!("notes.set({read}, title=\"t\")")),
            ("set field", format!("notes.set(\"k\", title={read})")),
            ("remove", format!("notes.remove({read})")),
        ] {
            let plan = lowered(&collection_app(&[write])).unwrap();
            let (used, format, geometry) = reading(&plan);
            if !used.has(capability) {
                missed.push(format!("{} in {place}: uses [{used}]", capability.name()));
            }
            // The runner's optional links a stdlib call selects.
            let link = match capability {
                Capability::Geometry => Some(("geometry", geometry)),
                Capability::Format => Some(("format", format)),
                _ => None,
            };
            if let Some((name, false)) = link {
                missed.push(format!("{name} link in {place}"));
            }
        }
    }
    missed
}

#[test]
fn a_call_only_in_a_write_argument_selects_its_capability_and_link() {
    assert_eq!(missed(honest), Vec::<String>::new());
}

#[test]
fn seeded_reading_of_the_inner_plan_alone_misses_every_case() {
    let missed = missed(inner_only);
    // Three capabilities at five places, and the two links at the same five.
    assert_eq!(missed.len(), 3 * 5 + 2 * 5, "{missed:#?}");
}

/// A seed: a walk that skips the remove sites' arguments.
struct SkipsRemoves<'a>(&'a CollectionPlan);

impl Units for SkipsRemoves<'_> {
    fn plan(&self) -> &Plan {
        self.0.plan()
    }
    fn each_unit(&self, f: &mut dyn FnMut(Code)) {
        self.0.plan().each_code(f);
        for site in &self.0.declaration().sites {
            if site.operation != exact_plan::collection::Operation::Remove {
                f(site.argument);
            }
        }
    }
}

fn skipping_removes(plan: &CollectionPlan) -> (Uses, bool, bool) {
    let walk = SkipsRemoves(plan);
    let links = RunnerLinks::required_units(&walk);
    (
        uses_units(&walk),
        links.format.is_some(),
        links.geometry.is_some(),
    )
}

#[test]
fn seeded_walk_skipping_remove_sites_misses_every_remove_case() {
    let missed = missed(skipping_removes);
    // Three capabilities and two links, each at the remove site only.
    assert_eq!(missed.len(), 3 + 2, "{missed:#?}");
    assert!(
        missed.iter().all(|m| m.contains("in remove")),
        "{missed:#?}"
    );
}

#[test]
fn the_notes_corpus_uses_are_unchanged() {
    for name in [
        "origin-collection.contract",
        "origin-collection-set.contract",
    ] {
        let path = format!("{}/../contract/corpus/{name}", env!("CARGO_MANIFEST_DIR"));
        let plan = lowered(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(!plan.declaration().sites.is_empty(), "{name}");
        assert_eq!(uses_units(&plan), uses(plan.plan()), "{name}");
        assert_eq!(uses_units(&plan).to_string(), "collections", "{name}");
    }
}

/// A walk that counts the units it hands on.
struct Counting<'a, P: Units> {
    units: &'a P,
    walked: Cell<usize>,
}

impl<P: Units> Units for Counting<'_, P> {
    fn plan(&self) -> &Plan {
        self.units.plan()
    }
    fn each_unit(&self, f: &mut dyn FnMut(Code)) {
        self.units.each_unit(&mut |code| {
            self.walked.set(self.walked.get() + 1);
            f(code)
        })
    }
}

fn walked(units: &impl Units) -> (Uses, usize) {
    let counting = Counting {
        units,
        walked: Cell::new(0),
    };
    let used = uses_units(&counting);
    (used, counting.walked.get())
}

/// `uses_units` walks every unit once, beyond `uses` of the plan, which walks the plan's
/// own ranges by `each_code` as `main` does.
const WALKS: usize = 1;

#[test]
fn the_units_reading_of_an_ordinary_plan_walks_its_ranges_once() {
    let plan = contract::compile(
        "component A\n  state w = \"\"\n  action go\n    w = frame(\"box\").width.toString()\n  view\n    column id=\"box\"\n      button \"Go\" press=go\n",
    )
    .unwrap();
    let mut ranges = 0;
    plan.each_code(&mut |_| ranges += 1);
    let (used, walked) = walked(&plan);
    assert_eq!(used, uses(&plan));
    assert_eq!(used.to_string(), "geometry");
    assert_eq!(walked, WALKS * ranges);
}

#[test]
fn a_collection_plan_walks_each_argument_once_per_walk_at_two_sizes() {
    for writes in [4, 32] {
        let plan = lowered(&collection_app(
            &(0..writes)
                .map(|i| format!("notes.put(Note(id=\"{i}\", title=s))"))
                .collect::<Vec<_>>(),
        ))
        .unwrap();
        let mut ranges = 0;
        plan.plan().each_code(&mut |_| ranges += 1);
        assert_eq!(plan.declaration().sites.len(), writes);
        let (used, walked) = walked(&plan);
        assert_eq!(used, uses_units(&plan));
        assert_eq!(walked, WALKS * (ranges + writes), "{writes} writes");
        println!("writes={writes}: ranges={ranges}, units walked={walked}");
    }
}

/// Construction's check walks an ordinary plan's ranges once, as before; a collection
/// plan's walk adds its write arguments, so a link only an argument needs is refused by
/// name. The inner plan alone, the seed, accepts it.
#[test]
fn the_construction_check_reads_every_unit_once() {
    let plan = contract::compile(
        "component A\n  state w = \"\"\n  action go\n    w = frame(\"box\").width.toString()\n  view\n    column id=\"box\"\n      button \"Go\" press=go\n",
    )
    .unwrap();
    let mut ranges = 0;
    plan.each_code(&mut |_| ranges += 1);
    let counting = Counting {
        units: &plan,
        walked: Cell::new(0),
    };
    assert_eq!(RunnerLinks::ALL.check_units(&counting), Ok(()));
    assert_eq!(counting.walked.get(), ranges);
    let framed = "notes.put(Note(id=\"k\", title=frame(\"box\").width.toString()))";
    let collection = lowered(&collection_app(&[framed.to_string()])).unwrap();
    let without = RunnerLinks {
        geometry: None,
        ..RunnerLinks::ALL
    };
    let named = "missing links: geometry; supply these capability links";
    assert_eq!(without.check_units(&collection), Err(named.to_string()));
    assert_eq!(without.check(collection.plan()), Ok(()));
    let mut inner = 0;
    collection.plan().each_code(&mut |_| inner += 1);
    let counting = Counting {
        units: &collection,
        walked: Cell::new(0),
    };
    assert_eq!(RunnerLinks::ALL.check_units(&counting), Ok(()));
    assert_eq!(counting.walked.get(), inner + 1);
}

/// A call's arguments written from the table's parameter types, or `None`
/// for a type the generator does not write.
fn arguments(params: &[serde_json::Value], literal: bool) -> Option<Vec<String>> {
    params
        .iter()
        .map(|p| {
            let p = p.as_str()?;
            Some(
                if let Some(first) = p.split(" | ").find(|t| t.starts_with('"')) {
                    first.to_string()
                } else if p.contains("..=") {
                    "2".to_string()
                } else {
                    match p {
                        "number" | "number | string" => "n".to_string(),
                        "string" | "any" if literal => "\"box\"".to_string(),
                        "string" | "any" => "s".to_string(),
                        _ => return None,
                    }
                },
            )
        })
        .collect()
}

/// The call as a string a row's `title` takes, by what it returns.
fn as_title(call: &str, returns: &str) -> Option<String> {
    Some(match returns {
        "string" => call.to_string(),
        "number" | "bool" => format!("{call}.toString()"),
        "Geometry" => format!("{call}.width.toString()"),
        "list<string>" => format!("{call}.length.toString()"),
        "option<string>" => format!("match {call} {{ case some(v) => v, case none => \"\" }}"),
        _ => return None,
    })
}

/// Every stdlib call the generator can write, in an action and in an add's
/// argument, as the call itself or as a method of its first argument, with
/// every parameter and without its optional ones.
fn generated() -> Vec<(String, Plan, CollectionPlan)> {
    let path = format!("{}/../plan/tables/format.json", env!("CARGO_MANIFEST_DIR"));
    let table: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut accepted = Vec::new();
    for entry in table["stdlib"].as_array().unwrap() {
        let name = entry["name"].as_str().unwrap();
        let returns = entry["returns"].as_str().unwrap_or("");
        let params = entry["params"].as_array().unwrap();
        let optional = entry["optional"].as_array().map_or(0, Vec::len);
        let mut calls = Vec::new();
        for (literal, given) in [false, true]
            .into_iter()
            .flat_map(|l| [(l, params.len()), (l, params.len() - optional)])
        {
            let Some(args) = arguments(&params[..given], literal) else {
                continue;
            };
            calls.push(format!("{name}({})", args.join(", ")));
            if let Some((first, rest)) = args.split_first() {
                calls.push(format!("{first}.{name}({})", rest.join(", ")));
            }
        }
        for call in calls {
            let Some(title) = as_title(&call, returns) else {
                continue;
            };
            let action = format!(
                "component A\n  state n = 3\n  state s = \"box\"\n  state w = \"\"\n  action go\n    w = {title}\n  view\n    column id=\"box\"\n      button \"Go\" press=go\n"
            );
            let (Ok(ordinary), Ok(collection)) = (
                contract::compile(&action),
                lowered(&collection_app(&[format!(
                    "notes.add(Note(title={title}))"
                )])),
            ) else {
                continue;
            };
            accepted.push((title, ordinary, collection));
            break;
        }
    }
    accepted
}

fn links(plan: &Plan) -> (bool, bool) {
    let links = RunnerLinks::required(plan);
    (links.format.is_some(), links.geometry.is_some())
}

/// The selecting calls the generator wrote, and those whose argument
/// reading misses what the same call in an action selects.
fn generated_misses(reading: Reading) -> (usize, Vec<String>) {
    let mut selecting = 0;
    let mut missed = Vec::new();
    for (title, ordinary, collection) in generated() {
        let used = uses(&ordinary);
        let (format, geometry) = links(&ordinary);
        if used.is_empty() && !format && !geometry {
            continue;
        }
        selecting += 1;
        let (in_write, write_format, write_geometry) = reading(&collection);
        if !used.beyond(in_write).is_empty()
            || (format && !write_format)
            || (geometry && !write_geometry)
        {
            missed.push(format!("{title}: action [{used}], write [{in_write}]"));
        }
    }
    (selecting, missed)
}

/// The capability-selecting calls of the stdlib: five `format` entries,
/// six geometry reads and the two case mappings.
const SELECTING: usize = 13;

#[test]
fn every_capability_selecting_stdlib_call_in_a_write_argument_is_used() {
    let (selecting, missed) = generated_misses(honest);
    println!("generated selecting calls: {selecting}");
    assert!(selecting >= SELECTING, "only {selecting} generated");
    assert_eq!(missed, Vec::<String>::new());
}

#[test]
fn seeded_inner_plan_reading_misses_every_generated_call() {
    let (selecting, missed) = generated_misses(inner_only);
    assert!(selecting >= SELECTING, "only {selecting} generated");
    assert_eq!(missed.len(), selecting, "{missed:#?}");
}

/// Which optional links `links` holds, seek among the lists' entries.
fn selected(links: RunnerLinks) -> [bool; 12] {
    [
        links.requests.is_some(),
        links.transport.is_some(),
        links.surface_answer.is_some(),
        links.router.is_some(),
        links.lists.is_some(),
        links.lists.is_some_and(|lists| lists.has_seek()),
        links.canvas.is_some(),
        links.format.is_some(),
        links.geometry.is_some(),
        links.grants.is_some(),
        links.keyframes.is_some(),
        links.text_axes.is_some(),
    ]
}

/// Corpus plans with no collection that compile: the agreement below fails under it.
const ORDINARY_CORPUS: usize = 40;

/// An ordinary product reads a plan by `main`'s walks (`uses`, `RunnerLinks::required`,
/// `check`); the origin path reads its units by its own. The two copies give every corpus
/// plan with no collection the same answer.
#[test]
fn both_readings_agree_on_every_corpus_plan_with_no_collection() {
    let dir = format!("{}/../contract/corpus", env!("CARGO_MANIFEST_DIR"));
    let mut compared = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "contract") {
            continue;
        }
        let Ok(plan) = contract::compile(&std::fs::read_to_string(&path).unwrap()) else {
            continue;
        };
        let name = path.display();
        assert_eq!(uses_units(&plan), uses(&plan), "{name}");
        let main = RunnerLinks::required(&plan);
        assert_eq!(
            selected(RunnerLinks::required_units(&plan)),
            selected(main),
            "{name}"
        );
        for links in [RunnerLinks::CORE, main, RunnerLinks::ALL] {
            assert_eq!(links.check_units(&plan), links.check(&plan), "{name}");
        }
        compared += 1;
    }
    println!("corpus plans compared: {compared}");
    assert!(compared >= ORDINARY_CORPUS, "only {compared} compiled");
}
