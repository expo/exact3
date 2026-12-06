use super::*;
use exact_core_engine::{edits, routes};
use exact_core_plan::{
    Links, BORDERS, BOUND_STYLE, CARRIED, LISTS, MOUNTED_STYLE, PROPERTY_WORDS, SCHEDULED,
    STATEFUL, STYLED, TABS,
};

#[test]
fn each_selected_entry_agrees_and_its_absence_refuses_at_admission() {
    let mut failures = vec![];
    let mut bits = 0u32;
    macro_rules! pair {
        ($name:literal, $bit:expr, $key:literal) => {{
            #[inline(never)]
            fn compare(bits: &mut u32, failures: &mut Vec<String>) {
                const WITH: Links = include!(concat!(env!("OUT_DIR"), "/", $name, ".with.rs"));
                const WITHOUT: Links =
                    include!(concat!(env!("OUT_DIR"), "/", $name, ".without.rs"));
                let p = Plan::decode(include_bytes!(concat!(
                    env!("OUT_DIR"),
                    "/",
                    $name,
                    ".plan"
                )))
                .unwrap();
                let bit = $bit;
                assert_eq!(WITH.selection() ^ WITHOUT.selection(), bit, "{}", $name);
                assert_eq!(WITH.selection() & bit, bit);
                assert_eq!(*bits & bit, 0);
                *bits |= bit;
                let missing = WITHOUT
                    .in_column(exact_core_plan::StyleColumn::Web)
                    .admit_linked::<{ WITHOUT.data.is_some() }, { WITHOUT.selection() }>(&p)
                    .unwrap()
                    .missing;
                let refusal = CoreEngine::<
                    { WITHOUT.data.is_some() },
                    { edits(&WITHOUT) },
                    { routes(&WITHOUT) },
                    { WITHOUT.selection() },
                >::product(&p, 7, measured(), WITHOUT)
                .err();
                if bit == LISTS {
                    assert!(refusal
                        .as_deref()
                        .unwrap()
                        .contains("Regenerate the product links with the list entry"));
                }
                let core = CoreEngine::<
                    { WITH.data.is_some() },
                    { edits(&WITH) },
                    { routes(&WITH) },
                    { WITH.selection() },
                >::product(&p, 7, measured(), WITH)
                .unwrap();
                let run = included(&p, core, $name);
                println!(
                    "{} {bit:#04x} without {missing:?}, with class {}",
                    $name,
                    run.class()
                );
                if missing.len() != 1
                    || !missing.contains_key($key)
                    || !refusal.as_deref().is_some_and(|s| s.contains($key))
                    || run.class() > 1
                {
                    failures.push(format!(
                        "{} needs {}: {missing:?}, {:?}",
                        $name, $key, run.every
                    ));
                }
            }
            compare(&mut bits, &mut failures);
        }};
    }
    pair!("columns", CARRIED, "prop.disabled");
    pair!("schedule", SCHEDULED, "send.schedule-unlinked");
    pair!("state", STATEFUL, "evaluator.unlinked");
    pair!("styles", STYLED, "style.unlinked");
    pair!("binding", BOUND_STYLE, "style-binding.computed");
    pair!("paint", MOUNTED_STYLE, "paint.unlinked");
    pair!("borders", BORDERS, "style.border-unlinked");
    pair!("words", PROPERTY_WORDS, "property-words.unlinked");
    pair!("lists", LISTS, "node.List");
    // The plan of the router's pair declares a tab, and the links without a router have none.
    pair!("routes", TABS, "routes.unlinked");
    assert_eq!(bits, u32::from(u8::MAX) | LISTS | TABS);
    pair!("button-frame", 0, "layout.button-frame-unlinked");
    pair!("flex", 0, "layout.solver.flex");
    pair!("grid", 0, "layout.solver.grid");
    pair!("style-value", 0, "style.value-unlinked");
    pair!("body", 0, "evaluator.body-unlinked");
    pair!("clips", 0, "layout.clips-unlinked");
    pair!("theme", 0, "theme.unlinked");
    pair!("regions", 0, "regions.unlinked");
    pair!("kept", 0, "regions.kept-unlinked");
    pair!("data", 0, "resources.unlinked");
    pair!("fetch", 0, "fetches.unlinked");
    pair!("send", 0, "send.unlinked");
    pair!("call-send", 0, "send.call-unlinked");
    pair!("baked", 0, "style-literal.unlinked");
    pair!("bound-paint", 0, "paint.binding-unlinked");
    pair!("bound-box", 0, "style.binding-unlinked");
    pair!("bound-value", 0, "style.value-unlinked");

    pair!("metric", 0, "style.metric-unlinked");
    pair!("edge-binding", 0, "style.border-binding-unlinked");
    pair!("fixed-paint", 0, "paint.unlinked");
    pair!("named", 0, "style.named-unlinked");
    assert!(failures.is_empty(), "{failures:#?}");
}

fn included(p: &Plan, core: impl Engine + Deadlines + Placed, name: &str) -> Run {
    let mut run = Run::default();
    let mut host = Host::new(core, p);
    let links = exact_engine_interim::Linked(
        super::Links::ALL,
        exact_apple_session::accessibility::ACCESSIBLE_RECEIPTS,
    );
    let engine = exact_engine_interim::Calling::<exact_engine_calls::AppSources>::new(
        &p.encode(),
        7,
        Box::new(Measurer),
        VIEWPORT,
        links,
    )
    .unwrap();
    let mut reference = Host::new(engine, &p);
    open(&mut run, &mut host, &mut reference);
    if p.bindings.iter().any(|b| {
        b.kind == exact_plan::BindingKind::Prop
            && b.id == exact_kernel::PropId::TestId as u16
            && exact_core_plan::literal_value(p, &b).is_some_and(|v| v.as_str() == Some("apply"))
    }) {
        let edit = contract_difftest::script::Event::Tap("apply".into());
        for _ in 0..2 {
            let a = case_input(&mut host, &edit);
            let b = case_input(&mut reference, &edit);
            assert_eq!(a, Ok((Verdict::Queued, Verdict::Accepted)), "{name}");
            run.compare("press", "input", a, b);
            run.checkpoint("press", &mut host, &mut reference);
        }
    }
    run
}
