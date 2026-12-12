//! Verify every selected Core product link matches unselected `CoreEngine` and refuses
//! admission when omitted.
use exact_core_engine::{edits, routes, CoreEngine, HostInputs};
use exact_core_plan::{
    Links, StyleColumn, BORDERS, BOUND_STYLE, CARRIED, LISTS, MOUNTED_STYLE, PROPERTY_WORDS,
    SCHEDULED, STATEFUL, STYLED, TABS,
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
fn descriptions_between_conditions_keep_their_margins() {
    const WITH: Links = include!(concat!(env!("OUT_DIR"), "/descriptions-between.with.rs"));
    const WITHOUT: Links = include!(concat!(env!("OUT_DIR"), "/descriptions-between.without.rs"));
    let plan = Plan::decode(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/descriptions-between.plan"
    )))
    .unwrap();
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
    for (turn, (index, y)) in [(2, 36.), (1, 24.), (2, 36.)].into_iter().enumerate() {
        drain_scene(&mut product, &mut actual);
        drain_scene(&mut full, &mut expected);
        let frames = |s: &Snapshot| {
            let root = s.item(s.tables().roots[0]).unwrap();
            let dl = s.item(root.children[index]).unwrap();
            (dl.node.y, s.item(dl.children[1]).unwrap().node.x)
        };
        assert_eq!(frames(&expected), (y, 40.));
        assert_eq!(frames(&actual), frames(&expected));
        assert_eq!(actual.tables(), expected.tables());
        if turn == 2 {
            break;
        }
        let node = *actual
            .item(actual.tables().roots[0])
            .unwrap()
            .children
            .last()
            .unwrap();
        assert_eq!(product.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(full.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(product.run(), Verdict::Accepted);
        assert_eq!(full.run(), Verdict::Accepted);
    }
    assert_eq!(
        WITH.selection() ^ WITHOUT.selection(),
        exact_core_plan::CONDITIONAL_DESCRIPTIONS
    );
    let missing = WITH
        .in_column(StyleColumn::Web)
        .admit_linked::<{ WITH.data.is_some() }, { WITHOUT.selection() }>(&plan)
        .unwrap()
        .missing;
    for tag in ["dl", "dd"] {
        assert_eq!(
            missing.get(&format!("value.prop.semanticTag.{tag}")),
            Some(&1),
            "{missing:?}"
        );
    }
}

#[test]
fn each_selected_entry_agrees_and_its_absence_refuses_at_admission() {
    let mut failures = vec![];
    let mut bits = 0u32;
    macro_rules! pair {
        ($name:literal, $bit:expr, $($key:literal),+) => {{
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
                let keys = [$($key),+];
                if missing.len() != keys.len()
                    || keys.iter().any(|&key| !missing.contains_key(key)
                        || !refusal.as_deref().is_some_and(|s| s.contains(key)))
                    || !ok
                {
                    failures.push(format!(
                        "{} needs {keys:?}: {missing:?}, refusal={refusal:?}, tables_equal={ok}",
                        $name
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
    pair!("routes", TABS, "routes.unlinked");
    pair!(
        "descriptions",
        exact_core_plan::CONDITIONAL_DESCRIPTIONS,
        "value.prop.semanticTag.dl",
        "value.prop.semanticTag.dd"
    );
    assert_eq!(
        bits,
        u32::from(u8::MAX) | LISTS | TABS | exact_core_plan::CONDITIONAL_DESCRIPTIONS
    );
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
