use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use syn::{Item, TraitItem, Visibility};

type Methods = BTreeMap<String, Vec<String>>;

// Event and Question enter through post and sync. Reply enters through deliver.
// ShownInput wraps Event, so its payload is covered by the same inventory.
const INPUTS: &[(&str, &[&str])] = &[
    (
        "Event",
        &[
            "Back", "Clock", "Native", "Observed", "Press", "Scroll", "Shown", "Submit", "Text",
        ],
    ),
    ("Question", &["Find", "SetToken", "Site", "Sources", "Text"]),
    ("SessionActivity", &["Running", "Suspended"]),
    ("Reply", &["Called", "Drawn", "Failed", "Response"]),
];

fn enum_items(file: &syn::File, name: &str) -> BTreeSet<String> {
    let mut declarations = file.items.iter().filter_map(|item| match item {
        Item::Enum(item) if item.ident == name => Some(item),
        _ => None,
    });
    let declaration = declarations
        .next()
        .unwrap_or_else(|| panic!("missing {name}"));
    assert!(declarations.next().is_none(), "duplicate {name}");
    declaration
        .variants
        .iter()
        .map(|variant| variant.ident.to_string())
        .collect()
}

fn input_changes(api: &syn::File, explorer: &syn::File) -> Vec<String> {
    let mut errors = vec![];
    for (input, variants) in INPUTS {
        let actual = enum_items(api, input);
        let expected: BTreeSet<_> = variants.iter().map(|name| (*name).to_owned()).collect();
        for added in actual.difference(&expected) {
            errors.push(format!("{input}::{added}: new engine input"));
        }
        for removed in expected.difference(&actual) {
            errors.push(format!("{input}::{removed}: engine input removed"));
        }
    }
    let steps: BTreeSet<_> = MAPPING
        .iter()
        .filter_map(|(_, coverage)| match coverage {
            Step(step) => Some(format!("{step:?}")),
            Awaited(_) => None,
        })
        .collect();
    for added in enum_items(explorer, "StepKind").difference(&steps) {
        errors.push(format!(
            "StepKind::{added}: explorer step without a boundary mapping"
        ));
    }
    errors
}

fn declarations(items: &[Item], methods: &mut Methods) {
    for item in items {
        match item {
            Item::Trait(item) if matches!(item.vis, Visibility::Public(_)) => {
                // The engine calls Platform to measure. The carrier does not drive it.
                if item.ident == "Platform" {
                    continue;
                }
                let names = item.items.iter().filter_map(|member| {
                    if let TraitItem::Fn(method) = member {
                        Some(method.sig.ident.to_string())
                    } else {
                        None
                    }
                });
                assert!(
                    methods
                        .insert(item.ident.to_string(), names.collect())
                        .is_none(),
                    "duplicate trait name {}",
                    item.ident
                );
            }
            Item::Mod(item) => {
                if let Some((_, items)) = &item.content {
                    declarations(items, methods);
                }
            }
            _ => {}
        }
    }
}

fn sources(dir: &Path, methods: &mut Methods, added_method: bool) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, methods, added_method);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let source = fs::read_to_string(&path).unwrap();
            let mut file = syn::parse_file(&source).unwrap_or_else(|error| {
                panic!("parse {}: {error}", path.display());
            });
            if added_method && path.file_name().unwrap() == "lib.rs" {
                let mut engines: Vec<_> = file
                    .items
                    .iter_mut()
                    .filter_map(|item| match item {
                        Item::Trait(item) if item.ident == "Engine" => Some(item),
                        _ => None,
                    })
                    .collect();
                let [engine] = engines.as_mut_slice() else {
                    panic!("one Engine declaration");
                };
                engine.items.push(syn::parse_quote!(
                    fn reload_preserving_durable_work(&mut self);
                ));
            }
            declarations(&file.items, methods);
        }
    }
}

fn inventory(added_method: bool) -> Methods {
    let mut methods = BTreeMap::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../engine/api/src"),
        &mut methods,
        added_method,
    );
    methods
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum StepKind {
    OpenFixture,
    PressAdmission,
    ShownAdmission,
    CaptureShown,
    RunInput,
    AgentBarrier,
    DeliverReply,
    TakeCalls,
    TakeHttp,
    TakeCancelled,
    InspectCapability,
    TakeRevision,
    AcknowledgeRevision,
    ReadTurns,
    InstallLiveClock,
    ReadDeadline,
    CaptureArm,
    PostWake,
    PostSessionActivity,
    Resize,
}

enum Coverage {
    Step(StepKind),
    Awaited(&'static str),
}

use Coverage::{Awaited, Step};
use StepKind::*;

// Steps include the carrier operations performed around a model command.
const MAPPING: &[(&str, Coverage)] = &[
    ("Engine::info", Step(InspectCapability)),
    ("Engine::post", Step(PressAdmission)),
    (
        "Engine::post_worker",
        Awaited("the worker tests exercise the timed and untimed mailbox"),
    ),
    ("Engine::run", Step(RunInput)),
    ("Engine::sync", Step(AgentBarrier)),
    ("Engine::deliver", Step(DeliverReply)),
    (
        "Engine::replay_delivery",
        Awaited("session journal replay tests drive this entry"),
    ),
    ("Engine::take_work", Step(TakeHttp)),
    ("Engine::take_cancelled", Step(TakeCancelled)),
    (
        "Engine::completions_held",
        Awaited("the explorer offers each reply at the door and has no carrier that holds one"),
    ),
    ("Engine::resize", Step(Resize)),
    (
        "Engine::resize_recorded",
        Awaited("session journal replay tests drive this entry"),
    ),
    ("Engine::acknowledge", Step(AcknowledgeRevision)),
    (
        "Engine::refuse",
        Awaited("the explorer does not reject a publication in flight"),
    ),
    ("Engine::take_revision", Step(TakeRevision)),
    ("Engine::open", Step(OpenFixture)),
    (
        "Engine::url",
        Awaited("fixtures open one route and do not query its canonical URL"),
    ),
    ("Engine::turns", Step(ReadTurns)),
    ("ShownInputs::shown_identity", Step(CaptureShown)),
    ("ShownInputs::post_shown", Step(ShownAdmission)),
    ("Deadlines::live_clock", Step(InstallLiveClock)),
    ("Deadlines::deadline", Step(ReadDeadline)),
    ("Deadlines::armed_deadline", Step(CaptureArm)),
    ("Deadlines::post_deadline", Step(PostWake)),
    (
        "SessionLifecycle::post_session_activity",
        Step(PostSessionActivity),
    ),
    (
        "SessionLifecycle::post_viewport",
        Awaited("the lifecycle conformance suite posts and presents both viewport samples"),
    ),
    ("Calls::take_calls", Step(TakeCalls)),
    (
        "DialogCommands::acknowledge_dialogs",
        Awaited("the explorer applies no dialog commands"),
    ),
    (
        "DialogCommands::set_presented_dialogs",
        Awaited("the explorer presents no dialogs"),
    ),
    (
        "InsetViewport::resize_with_insets",
        Awaited("no fixture reports safe area insets"),
    ),
    ("Draws::take_draws", Awaited("no drawing request carrier")),
    (
        "Draws::take_draw_retirements",
        Awaited("no retained draw requests to retire"),
    ),
    (
        "Draws::draw_failure",
        Awaited("no fixture submits a failed drawing"),
    ),
    (
        "Draws::take_canvas_revision",
        Awaited("no Canvas publication carrier"),
    ),
    (
        "Draws::acknowledge_canvas",
        Awaited("no applied Canvas publication to acknowledge"),
    ),
    (
        "Draws::refuse_canvas",
        Awaited("no Canvas publication in flight to refuse"),
    ),
    (
        "ImageObservations::image_sizes",
        Awaited("no image-size observation carrier"),
    ),
];

fn compare(methods: &Methods, mapping: &[(&str, Coverage)]) -> Vec<String> {
    let mut remaining = BTreeMap::new();
    for (trait_name, names) in methods {
        for method in names {
            remaining.insert(format!("{trait_name}::{method}"), ());
        }
    }
    let mut errors = Vec::new();
    let mut steps = BTreeSet::new();
    for (method, coverage) in mapping {
        if remaining.remove(*method).is_none() {
            errors.push(format!("{method}: duplicate mapping or undeclared method"));
        }
        match coverage {
            Step(step) if !steps.insert(*step) => {
                errors.push(format!("{method}: step {step:?} already mapped"));
            }
            Awaited(reason) if reason.trim().is_empty() => {
                errors.push(format!("{method}: explain why the step is awaited"));
            }
            Step(_) | Awaited(_) => {}
        }
    }
    errors.extend(
        remaining
            .keys()
            .map(|method| format!("{method}: missing step mapping or named exception")),
    );
    errors
}

#[test]
fn host_methods_have_exact_step_coverage() {
    let methods = inventory(false);
    for (name, items) in &methods {
        println!("{name}: {}", items.len());
    }
    for (name, coverage) in MAPPING {
        match coverage {
            Step(step) => println!("{name} = {step:?}"),
            Awaited(reason) => println!("not yet a step: {name}: {reason}"),
        }
    }
    println!(
        "{} methods, {} mapped steps",
        methods.values().map(Vec::len).sum::<usize>(),
        MAPPING
            .iter()
            .filter(|(_, coverage)| matches!(coverage, Step(_)))
            .count()
    );
    let errors = compare(&methods, MAPPING);
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn census_refuses_an_added_method_and_a_removed_mapping() {
    let added = compare(&inventory(true), MAPPING);
    assert_eq!(
        added,
        ["Engine::reload_preserving_durable_work: missing step mapping or named exception"]
    );
    println!("added method refused: {}", added[0]);

    let missing = compare(&inventory(false), &MAPPING[1..]);
    assert_eq!(
        missing,
        [format!(
            "{}: missing step mapping or named exception",
            MAPPING[0].0
        )]
    );
    println!("removed mapping refused: {}", missing[0]);
}

fn durable_gap_rows(api: &syn::File, explorer: &syn::File, methods: &Methods) -> Vec<String> {
    let catalog: toml::Value = include_str!("../findings.toml").parse().unwrap();
    let gaps: BTreeSet<_> = catalog["gap"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        gaps,
        BTreeSet::from(["durable-checkpoint-import", "durable-work-reload"])
    );
    let mut changes = compare(methods, MAPPING);
    changes.extend(input_changes(api, explorer));
    changes
}

#[test]
fn durable_gaps_match_the_engine_and_explorer_input_lists() {
    let api = syn::parse_file(include_str!("../../engine/api/src/lib.rs")).unwrap();
    let explorer = syn::parse_file(include_str!("census.rs")).unwrap();
    assert_eq!(
        durable_gap_rows(&api, &explorer, &inventory(false)),
        Vec::<String>::new()
    );
}

#[test]
fn a_new_durable_input_requires_revisiting_the_gap() {
    let mut api = syn::parse_file(include_str!("../../engine/api/src/lib.rs")).unwrap();
    let mut explorer = syn::parse_file(include_str!("census.rs")).unwrap();
    for (file, name) in [(&mut api, "Event"), (&mut explorer, "StepKind")] {
        let input = file
            .items
            .iter_mut()
            .find_map(|item| match item {
                Item::Enum(item) if item.ident == name => Some(item),
                _ => None,
            })
            .unwrap();
        input.variants.push(syn::parse_quote!(ImportCheckpoint));
    }
    let changes = durable_gap_rows(&api, &explorer, &inventory(true));
    println!("Durable input seed requires review: {changes:?}");
    assert_eq!(
        changes,
        [
            "Engine::reload_preserving_durable_work: missing step mapping or named exception",
            "Event::ImportCheckpoint: new engine input",
            "StepKind::ImportCheckpoint: explorer step without a boundary mapping",
        ]
    );
}
