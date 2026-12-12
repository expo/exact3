//! Verify every selected Core product link matches unselected `CoreEngine` and refuses
//! admission when omitted.
use exact_core_engine::{edits, routes, CoreEngine, HostInputs};
use exact_core_plan::{
    Links, StyleColumn, BORDERS, BOUND_STYLE, CARRIED, HIDDEN_TEXT, LISTS, MOUNTED_STYLE,
    PROPERTY_WORDS, ROOT_FONT, SCHEDULED, STATEFUL, STYLED, TABS,
};
use exact_engine_api::*;
use exact_plan::Plan;
use exact_scene::Snapshot;

const VIEWPORT: Viewport = Viewport {
    width: 390.,
    height: 844.,
    font: 17.,
};

struct Measurer;
impl exact_scene::text::StyledPlatform for Measurer {
    fn measure(&self, request: &exact_scene::text::Measurement<'_>) -> Metrics {
        let text: String = request
            .runs
            .iter()
            .map(|r| AsRef::<str>::as_ref(&r.text))
            .collect();
        let size = request.runs.first().map_or(17., |r| r.style.font_size);
        let width = (text.chars().count() as f32 * size * 0.5).max(1.);
        let width = match request.width {
            exact_scene::text::AxisOffer::Definite(limit) => width.min(limit),
            exact_scene::text::AxisOffer::MinContent | exact_scene::text::AxisOffer::MaxContent => {
                width
            }
        };
        Metrics {
            width,
            height: size * 1.2,
            baseline: size,
        }
    }
}

fn measured() -> HostInputs {
    HostInputs {
        viewport: VIEWPORT,
        platform: Box::new(Measurer),
        column: StyleColumn::Web,
    }
}

fn drain_scene(engine: &mut impl Engine, snapshot: &mut Snapshot) {
    while let Some(rev) = engine.take_revision().unwrap() {
        let h = rev.header;
        snapshot.apply(&rev).unwrap();
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
            Verdict::Accepted
        );
    }
}

#[test]
fn route_text_colour_tracks_the_selected_tab() {
    const WITH: Links = include!(concat!(env!("OUT_DIR"), "/route-colour.with.rs"));
    const WITHOUT: Links = include!(concat!(env!("OUT_DIR"), "/route-colour.without.rs"));
    let plan = Plan::decode(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/route-colour.plan"
    )))
    .unwrap();

    fn find(engine: &mut impl Engine, id: &str) -> Node {
        let Answered::Node(Some(node)) =
            engine.sync(Question::Find { test_id: id.into() }).unwrap()
        else {
            panic!("missing {id}");
        };
        node
    }

    fn check(mut engine: impl Engine) {
        engine.open("/").unwrap();
        let mut scene = Snapshot::default();
        let home = (0x111111ff, 0xeeeeeeff);
        let cart = (0x222222ff, 0xddddddff);
        for (press, expected) in [(None, home), (Some("cart"), cart), (Some("home"), home)] {
            if let Some(id) = press {
                let node = find(&mut engine, id);
                assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
                assert_eq!(engine.run(), Verdict::Accepted);
            }
            drain_scene(&mut engine, &mut scene);
            let node = find(&mut engine, "name");
            let (colour, _) = scene.row::<exact_scene::TextColour>(node).unwrap();
            assert_eq!((colour.light, colour.dark), expected);
        }
    }

    check(CoreEngine::new(&plan, 7, measured()).unwrap());
    check(
        CoreEngine::<
            { WITH.data.is_some() },
            { edits(&WITH) },
            { routes(&WITH) },
            { WITH.selection() },
        >::product(&plan, 7, measured(), WITH)
        .unwrap(),
    );
    assert_eq!(
        WITH.selection() ^ WITHOUT.selection(),
        exact_core_plan::GUARD_CALLS
    );
    let missing = WITHOUT
        .in_column(StyleColumn::Web)
        .admit_linked::<{ WITHOUT.data.is_some() }, { WITHOUT.selection() }>(&plan)
        .unwrap()
        .missing;
    assert_eq!(
        missing.get("style-binding.computed"),
        Some(&1),
        "{missing:?}"
    );
}

#[test]
fn grid_choices_only_need_the_mounted_table_in_the_keyed_forest() {
    const LINKS: Links = include!(concat!(env!("OUT_DIR"), "/grid-choice-only.with.rs"));
    const LITERAL: Links = include!(concat!(env!("OUT_DIR"), "/grid-lines.with.rs"));
    const COLOUR: Links = include!(concat!(env!("OUT_DIR"), "/binding.with.rs"));
    let guard = |links: Links| links.styles.and_then(|unit| unit.grid?.guard_in_scope);
    assert!(guard(LITERAL).is_none());
    assert!(guard(COLOUR).is_none());
    assert!(guard(LINKS).is_some());
    const REGION: Links = include!(concat!(env!("OUT_DIR"), "/grid-region.with.rs"));
    const BETWEEN: Links = include!(concat!(env!("OUT_DIR"), "/grid-between.with.rs"));
    assert_ne!(BETWEEN.selection() & MOUNTED_STYLE, 0);
    assert_ne!(REGION.selection() & MOUNTED_STYLE, 0);
    assert_eq!(
        LINKS.selection() & (BOUND_STYLE | MOUNTED_STYLE),
        BOUND_STYLE
    );
}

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
                    .in_column(StyleColumn::Web)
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
                let mut selected = CoreEngine::<
                    { WITH.data.is_some() },
                    { edits(&WITH) },
                    { routes(&WITH) },
                    { WITH.selection() },
                >::product(&p, 7, measured(), WITH)
                .unwrap();
                let mut full = CoreEngine::new(&p, 7, measured()).unwrap();
                selected.open("/").unwrap();
                full.open("/").unwrap();
                let (mut s_snap, mut f_snap) = (Snapshot::default(), Snapshot::default());
                drain_scene(&mut selected, &mut s_snap);
                drain_scene(&mut full, &mut f_snap);
                let mut ok = s_snap.tables() == f_snap.tables();
                if p.bindings.iter().any(|b| {
                    b.kind == exact_plan::BindingKind::Prop
                        && b.id == exact_kernel_style::PropId::TestId as u16
                        && exact_core_plan::literal_value(&p, &b)
                            .is_some_and(|v| v.as_str() == Some("apply"))
                }) {
                    for _ in 0..2 {
                        let Answered::Node(Some(sn)) = selected
                            .sync(Question::Find {
                                test_id: "apply".into(),
                            })
                            .unwrap()
                        else {
                            panic!("{}: missing apply in selected", $name);
                        };
                        let Answered::Node(Some(fn_)) = full
                            .sync(Question::Find {
                                test_id: "apply".into(),
                            })
                            .unwrap()
                        else {
                            panic!("{}: missing apply in full", $name);
                        };
                        assert_eq!(selected.post(Event::Press { node: sn }), Verdict::Queued);
                        assert_eq!(selected.run(), Verdict::Accepted);
                        assert_eq!(full.post(Event::Press { node: fn_ }), Verdict::Queued);
                        assert_eq!(full.run(), Verdict::Accepted);
                        drain_scene(&mut selected, &mut s_snap);
                        drain_scene(&mut full, &mut f_snap);
                        ok &= s_snap.tables() == f_snap.tables();
                    }
                }
                if missing.len() != 1
                    || !missing.contains_key($key)
                    || !refusal.as_deref().is_some_and(|s| s.contains($key))
                    || !ok
                {
                    failures.push(format!(
                        "{} needs {}: {missing:?}, refusal={refusal:?}, tables_equal={ok}",
                        $name, $key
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
    pair!("root-font", ROOT_FONT, "command.setRootFontSize");
    pair!("paint", MOUNTED_STYLE, "paint.unlinked");
    pair!("borders", BORDERS, "style.border-unlinked");
    pair!("words", PROPERTY_WORDS, "property-words.unlinked");
    pair!("lists", LISTS, "node.List");
    pair!("routes", TABS, "routes.unlinked");
    pair!(
        "viewport-minima",
        exact_core_plan::VIEWPORT_MINIMA,
        "layout.positioned-viewport-geometry"
    );
    pair!(
        "caption",
        exact_core_plan::CENTERED_CAPTION,
        "layout.button-text-direction"
    );
    pair!("hidden-text", HIDDEN_TEXT, "style.visibility");
    assert_eq!(
        bits,
        u32::from(u8::MAX)
            | HIDDEN_TEXT
            | ROOT_FONT
            | LISTS
            | TABS
            | exact_core_plan::VIEWPORT_MINIMA
            | exact_core_plan::CENTERED_CAPTION
    );
    pair!("button-frame", 0, "layout.button-frame-unlinked");
    pair!("flex", 0, "layout.solver.flex");
    pair!("grid", 0, "layout.solver.grid");
    pair!("grid-choice-only", 0, "style.value-unlinked");
    pair!("grid-region", 0, "evaluator.body-unlinked");
    pair!("grid-between", 0, "evaluator.body-unlinked");
    pair!("grid-columns", 0, "style.value-unlinked");
    pair!("grid-lines", 0, "style.value-unlinked");
    pair!("style-value", 0, "style.value-unlinked");
    pair!("body", 0, "evaluator.body-unlinked");
    pair!("display-includes", 0, "evaluator.body-unlinked");
    pair!("display-prefix-suffix", 0, "evaluator.body-unlinked");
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
    pair!("display-empty", 0, "evaluator.body-unlinked");
    pair!("bound-value", 0, "style.value-unlinked");
    pair!("metric", 0, "style.metric-unlinked");
    pair!("edge-binding", 0, "style.border-binding-unlinked");
    pair!("fixed-paint", 0, "paint.unlinked");
    pair!("named", 0, "style.named-unlinked");
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn prefix_row_background_moves_between_retained_rows() {
    const WITH: Links = include!(concat!(env!("OUT_DIR"), "/prefix-rows.with.rs"));
    const WITHOUT: Links = include!(concat!(env!("OUT_DIR"), "/prefix-rows.without.rs"));
    let plan = Plan::decode(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/prefix-rows.plan"
    )))
    .unwrap();

    fn check(mut engine: impl Engine) {
        engine.open("/").unwrap();
        let mut scene = Snapshot::default();
        drain_scene(&mut engine, &mut scene);
        let root = scene.tables().roots[0];
        let &[button, first, second] = scene.item(root).unwrap().children.as_slice() else {
            panic!("expected the button and both search results");
        };
        let rows = [first, second];
        let generations = rows.map(|id| scene.item(id).unwrap().node.generation);
        let normal = (0xffffffff, 0x222222ff);
        let hit = (0xffcc88ff, 0x443311ff);
        for (turn, expected) in [[normal, normal], [hit, normal], [normal, hit]]
            .into_iter()
            .enumerate()
        {
            if turn != 0 {
                assert_eq!(engine.post(Event::Press { node: button }), Verdict::Queued);
                assert_eq!(engine.run(), Verdict::Accepted);
                drain_scene(&mut engine, &mut scene);
            }
            assert_eq!(scene.item(root).unwrap().children, [button, first, second]);
            assert_eq!(
                rows.map(|id| scene.item(id).unwrap().node.generation),
                generations
            );
            for (node, pair) in rows.into_iter().zip(expected) {
                let (paint, _) = scene.row::<exact_scene::Paint>(node).unwrap();
                assert_eq!((paint.background_light, paint.background_dark), pair);
            }
        }
    }

    check(CoreEngine::new(&plan, 7, measured()).unwrap());
    check(
        CoreEngine::<
            { WITH.data.is_some() },
            { edits(&WITH) },
            { routes(&WITH) },
            { WITH.selection() },
        >::product(&plan, 7, measured(), WITH)
        .unwrap(),
    );
    assert_eq!(
        WITH.selection() ^ WITHOUT.selection(),
        exact_core_plan::GUARD_CALLS
    );
    let missing = WITHOUT
        .in_column(StyleColumn::Web)
        .admit_linked::<{ WITHOUT.data.is_some() }, { WITHOUT.selection() }>(&plan)
        .unwrap()
        .missing;
    for key in ["style-binding.computed", "regions.style-binding.computed"] {
        assert_eq!(missing.get(key), Some(&1), "{missing:?}");
    }
    let foreign = Links {
        body: WITHOUT.body,
        ..WITH
    }
    .in_column(StyleColumn::Web)
    .admit_linked::<{ WITH.data.is_some() }, { WITH.selection() }>(&plan)
    .unwrap()
    .missing;
    assert_eq!(
        foreign.get("evaluator.body-unlinked"),
        Some(&1),
        "{foreign:?}"
    );
}

#[test]
fn display_slot_toggle_selects_the_conditional_store_proof() {
    const WITH: Links = include!(concat!(env!("OUT_DIR"), "/display-toggle.with.rs"));
    const WITHOUT: Links = include!(concat!(env!("OUT_DIR"), "/display-toggle.without.rs"));
    let plan = Plan::decode(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/display-toggle.plan"
    )))
    .unwrap();
    assert_eq!(
        WITH.selection() ^ WITHOUT.selection(),
        exact_core_plan::DISPLAY_TOGGLE
    );
    let missing = WITH
        .in_column(StyleColumn::Web)
        .admit_linked::<{ WITH.data.is_some() }, { WITHOUT.selection() }>(&plan)
        .unwrap()
        .missing;
    assert_eq!(
        missing.get("style-binding.computed"),
        Some(&1),
        "{missing:?}"
    );
    let mut product = CoreEngine::<
        { WITH.data.is_some() },
        { edits(&WITH) },
        { routes(&WITH) },
        { WITH.selection() },
    >::product(&plan, 7, measured(), WITH)
    .unwrap();
    product.open("/").unwrap();
    let mut scene = Snapshot::default();
    drain_scene(&mut product, &mut scene);
    let button = scene.item(scene.tables().roots[0]).unwrap().children[1];
    assert_eq!(scene.item(button).unwrap().node.y, 24.);
    for y in [0., 24.] {
        assert_eq!(product.post(Event::Press { node: button }), Verdict::Queued);
        assert_eq!(product.run(), Verdict::Accepted);
        drain_scene(&mut product, &mut scene);
        assert_eq!(scene.item(button).unwrap().node.y, y);
    }
}

#[test]
fn optional_display_selects_only_the_option_match() {
    const WITH: Links = include!(concat!(env!("OUT_DIR"), "/optional-display.with.rs"));
    const WITHOUT: Links = include!(concat!(env!("OUT_DIR"), "/optional-display.without.rs"));
    let plan = Plan::decode(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/optional-display.plan"
    )))
    .unwrap();
    assert_eq!(
        WITH.selection() ^ WITHOUT.selection(),
        exact_core_plan::OPTIONAL_DISPLAY
    );
    let missing = WITH
        .in_column(StyleColumn::Web)
        .admit_linked::<{ WITH.data.is_some() }, { WITHOUT.selection() }>(&plan)
        .unwrap()
        .missing;
    assert_eq!(
        missing.get("style-binding.computed"),
        Some(&1),
        "{missing:?}"
    );
    let foreign = Links {
        body: WITHOUT.body,
        ..WITH
    };
    let missing = foreign
        .in_column(StyleColumn::Web)
        .admit_linked::<{ WITH.data.is_some() }, { WITH.selection() }>(&plan)
        .unwrap()
        .missing;
    assert_eq!(
        missing.get("evaluator.body-unlinked"),
        Some(&1),
        "{missing:?}"
    );

    let mut product = CoreEngine::<
        { WITH.data.is_some() },
        { edits(&WITH) },
        { routes(&WITH) },
        { WITH.selection() },
    >::product(&plan, 7, measured(), WITH)
    .unwrap();
    let mut full = CoreEngine::new(&plan, 7, measured()).unwrap();
    product.open("/").unwrap();
    full.open("/").unwrap();
    let (mut actual, mut expected) = (Snapshot::default(), Snapshot::default());
    for (press, y) in [(None, 0.), (Some(1), 24.), (Some(2), 0.)] {
        if let Some(index) = press {
            let node = actual.item(actual.tables().roots[0]).unwrap().children[index];
            assert_eq!(product.post(Event::Press { node }), Verdict::Queued);
            assert_eq!(full.post(Event::Press { node }), Verdict::Queued);
            assert_eq!(product.run(), Verdict::Accepted);
            assert_eq!(full.run(), Verdict::Accepted);
        }
        drain_scene(&mut product, &mut actual);
        drain_scene(&mut full, &mut expected);
        assert_eq!(actual.tables(), expected.tables());
        let button = actual.item(actual.tables().roots[0]).unwrap().children[1];
        assert_eq!(actual.item(button).unwrap().node.y, y);
    }
}
