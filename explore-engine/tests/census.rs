use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use syn::visit::{self, Visit};
use syn::{Expr, ImplItem, Item, TraitItem, Visibility};

type Methods = BTreeMap<String, Vec<String>>;
const PRESS_GAP: &str = "no-synchronous-press-receiver";

// Event and Question enter through post and sync. Reply enters through deliver.
// ShownInput wraps Event, so its payload is covered by the same inventory.
const INPUTS: &[(&str, &[&str])] = &[
    (
        "Event",
        &[
            "Back",
            "Clock",
            "DismissModal",
            "Native",
            "Observed",
            "Press",
            "Scroll",
            "Shown",
            "Submit",
            "Text",
        ],
    ),
    ("Question", &["Find", "SetToken", "Site", "Sources", "Text"]),
    ("SessionActivity", &["Running", "Suspended"]),
    // No engine issues durable work, so no capability the explorer holds admits
    // Reply::Durable: both engines refuse it on the work they issue, which the
    // completion matrix's durable row tests (engine/api/tables/completions.toml).
    (
        "Reply",
        &["Called", "Drawn", "Durable", "Failed", "Response"],
    ),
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

fn sources(dir: &Path, methods: &mut Methods, added_method: Option<&TraitItem>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, methods, added_method);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let source = fs::read_to_string(&path).unwrap();
            let mut file = syn::parse_file(&source).unwrap_or_else(|error| {
                panic!("parse {}: {error}", path.display());
            });
            if let Some(method) = added_method
                && path.file_name().unwrap() == "lib.rs"
            {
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
                engine.items.push(method.clone());
            }
            declarations(&file.items, methods);
        }
    }
}

fn inventory(added_method: Option<&TraitItem>) -> Methods {
    let mut methods = BTreeMap::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../engine/api/src"),
        &mut methods,
        added_method,
    );
    methods
}

fn reload_method() -> TraitItem {
    syn::parse_quote!(
        fn reload_preserving_durable_work(&mut self);
    )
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
    ("Engine::next_turn_index", Awaited("record tests")),
    ("Engine::forget_turns", Awaited("record tests")),
    (
        "Engine::retire_step",
        Awaited("session retirement step driven at engine teardown"),
    ),
    (
        "KeptAnswers::open_kept",
        Awaited("kept-answer launch preloading is exercised by host transport tests"),
    ),
    (
        "KeptAnswers::take_kept",
        Awaited("kept-answer launch preloading is exercised by host transport tests"),
    ),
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
        "Durable::take_durable",
        Awaited(
            "no engine implements the durable class: it is typed at the door and its carriers come with packages after M2 (LLP 1177 §8)",
        ),
    ),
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
    (
        "Collections::collection_info",
        Awaited("the explorer drives the core engine without an origin collection"),
    ),
    (
        "Collections::take_collection_work",
        Awaited("the explorer drives the core engine without releasing collection work"),
    ),
    (
        "Collections::deliver_collection",
        Awaited("the explorer drives the core engine without a collection door"),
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

#[derive(Default)]
struct PressCalls(Vec<&'static str>);

fn path_is(path: &syn::Path, kind: &str, variant: &str) -> bool {
    path.segments.len() == 2 && path.segments[0].ident == kind && path.segments[1].ident == variant
}

impl<'ast> Visit<'ast> for PressCalls {
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let operation = match (call.method.to_string().as_str(), call.receiver.as_ref()) {
            (name @ ("action" | "barrier"), Expr::Path(receiver))
                if receiver.path.is_ident("host") =>
            {
                Some(if name == "action" {
                    "action"
                } else {
                    "barrier"
                })
            }
            ("post", Expr::Path(receiver)) if receiver.path.is_ident("self") => Some("post"),
            (name @ ("post_shown" | "sync"), Expr::Field(receiver))
                if matches!(&receiver.member, syn::Member::Named(field) if field == "engine")
                    && matches!(receiver.base.as_ref(), Expr::Path(base) if base.path.is_ident("self")) =>
            {
                match (name, call.args.first()) {
                    ("post_shown", _) => Some("post_shown"),
                    ("sync", Some(Expr::Struct(query)))
                        if path_is(&query.path, "Question", "Find") =>
                    {
                        Some("sync Question::Find")
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        self.0.extend(operation);
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_struct(&mut self, expression: &'ast syn::ExprStruct) {
        if path_is(&expression.path, "Event", "Press") {
            self.0.push("Event::Press");
        }
        visit::visit_expr_struct(self, expression);
    }
}

fn press_boundary_changes(methods: &Methods, host: &syn::File) -> Vec<String> {
    let api = syn::parse_file(include_str!("../../engine/api/src/lib.rs")).unwrap();
    let explorer = syn::parse_file(include_str!("census.rs")).unwrap();
    let adapter = syn::parse_file(include_str!("../src/lib.rs")).unwrap();
    let mut errors = compare(methods, MAPPING);
    errors.extend(input_changes(&api, &explorer));
    for (file, method, expected) in [
        (&adapter, "drive", &["action", "barrier"][..]),
        (host, "action", &["post"]),
        (host, "post", &["Event::Press", "post_shown"]),
        (host, "barrier", &["sync Question::Find"]),
    ] {
        let mut actual = PressCalls::default();
        for item in &file.items {
            let Item::Impl(item) = item else { continue };
            for member in &item.items {
                if let ImplItem::Fn(function) = member
                    && function.sig.ident == method
                {
                    actual.visit_block(&function.block);
                }
            }
        }
        if actual.0 != expected {
            errors.push(format!(
                "adapter {method} uses {:?}, expected {expected:?}",
                actual.0
            ));
        }
    }
    errors
        .into_iter()
        .map(|error| format!("{PRESS_GAP}: {error}"))
        .collect()
}

#[test]
fn host_methods_have_exact_step_coverage() {
    let methods = inventory(None);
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
    let errors = press_boundary_changes(
        &methods,
        &syn::parse_file(include_str!("../src/host.rs")).unwrap(),
    );
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn a_synchronous_press_receiver_requires_revisiting_the_gap() {
    let method = syn::parse_quote!(
        fn press_synchronously(&mut self, node: Node) -> Verdict;
    );
    let mut host = syn::parse_file(include_str!("../src/host.rs")).unwrap();
    let changes = press_boundary_changes(&inventory(Some(&method)), &host);
    println!("Synchronous press receiver seed requires review: {changes:?}");
    assert_eq!(
        changes,
        [format!(
            "{PRESS_GAP}: Engine::press_synchronously: missing step mapping or named exception"
        )]
    );

    let mut barriers: Vec<_> = host
        .items
        .iter_mut()
        .filter_map(|item| match item {
            Item::Impl(item) => Some(&mut item.items),
            _ => None,
        })
        .flatten()
        .filter_map(|item| match item {
            ImplItem::Fn(method) if method.sig.ident == "barrier" => Some(method),
            _ => None,
        })
        .collect();
    let [barrier] = barriers.as_mut_slice() else {
        panic!("{PRESS_GAP}: expected one adapter barrier");
    };
    barrier.block = syn::parse_quote!({ Ok(self.present()) });
    let changes = press_boundary_changes(&inventory(None), &host);
    println!("Missing query barrier seed requires review: {changes:?}");
    assert_eq!(
        changes,
        [format!(
            "{PRESS_GAP}: adapter barrier uses [], expected [\"sync Question::Find\"]"
        )]
    );
}

#[test]
fn census_refuses_an_added_method_and_a_removed_mapping() {
    let added = compare(&inventory(Some(&reload_method())), MAPPING);
    assert_eq!(
        added,
        ["Engine::reload_preserving_durable_work: missing step mapping or named exception"]
    );
    println!("added method refused: {}", added[0]);

    let missing = compare(&inventory(None), &MAPPING[1..]);
    assert_eq!(
        missing,
        [format!(
            "{}: missing step mapping or named exception",
            MAPPING[0].0
        )]
    );
    println!("removed mapping refused: {}", missing[0]);
}

/// The durable inputs the engine lacks are differences one test pins on both
/// sides, and no record is a bare gap.
fn durable_records(catalog: &toml::Value) -> Result<(), String> {
    if let Some(gaps) = catalog.get("gap").and_then(toml::Value::as_array) {
        return Err(format!("{} [[gap]] rows name no test", gaps.len()));
    }
    let contracted: BTreeSet<_> = catalog["contract"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| {
            row.get("test").and_then(toml::Value::as_str)
                == Some("durable_reload_and_checkpoint_import_pin_the_model_and_boundary")
        })
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    let expected = BTreeSet::from(["durable-checkpoint-import", "durable-work-reload"]);
    if contracted != expected {
        return Err(format!("durable contracts {contracted:?}"));
    }
    Ok(())
}

#[test]
fn a_durable_input_recorded_as_a_gap_is_refused() {
    let catalog = include_str!("../findings.toml");
    let contract = "[[contract]]\nname = \"durable-checkpoint-import\"";
    assert_eq!(catalog.matches(contract).count(), 1);
    let gap = contract.replace("contract", "gap");
    let seeded = catalog.replace(contract, &gap).parse().unwrap();
    let refused = durable_records(&seeded).unwrap_err();
    assert_eq!(refused, "1 [[gap]] rows name no test");
    println!("gap seed refused: {refused}");
}

fn durable_gap_rows(api: &syn::File, explorer: &syn::File, methods: &Methods) -> Vec<String> {
    let catalog: toml::Value = toml::from_str(include_str!("../findings.toml")).unwrap();
    durable_records(&catalog).unwrap();
    let mut changes = compare(methods, MAPPING);
    changes.extend(input_changes(api, explorer));
    changes
}

#[test]
fn durable_gaps_match_the_engine_and_explorer_input_lists() {
    let api = syn::parse_file(include_str!("../../engine/api/src/lib.rs")).unwrap();
    let explorer = syn::parse_file(include_str!("census.rs")).unwrap();
    assert_eq!(
        durable_gap_rows(&api, &explorer, &inventory(None)),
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
    let changes = durable_gap_rows(&api, &explorer, &inventory(Some(&reload_method())));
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
