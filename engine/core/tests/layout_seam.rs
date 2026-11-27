#[path = "support/interim_plan.rs"]
mod interim_plan;
use interim_plan::INTERIM_TEXT_PLAN;
extern crate alloc;
use exact_core as engine;
use exact_core::{layout_seam::*, style_ir::*, vm::*, CoreFault, CoreSession, CoreVerdict, SlotId};
#[path = "layout_seam/seeds.rs"]
mod seeds;

#[cfg(debug_assertions)]
#[test]
fn same_height_title_dirties_list() {
    let counts = seeds::edit_list(|_| Ok(()));
    assert!(seeds::isolated(counts), "{counts:?}");
}

fn property(p: StylePropId, v: StyleValue) -> StyleRule {
    StyleRule {
        selector: Selector::default(),
        specificity: 1,
        order: 0,
        property: p,
        operand: StyleOperand::Value(v),
    }
}
fn observed(s: &CoreSession, id: SlotId) -> LayoutOutput {
    s.reader().get(id).unwrap().layout.unwrap()
}

#[test]
fn compiled_plan_styles_reach_published_geometry_and_invalid_reload_is_atomic() {
    let mut dynamic = property(StylePropId::HEIGHT, StyleValue::Length(3200));
    dynamic.selector.focus = true;
    dynamic.order = 2;
    let style = StyleIr::compile(&[
        property(
            StylePropId::WIDTH,
            StyleValue::Calc(CalcExpr {
                length: -64,
                basis_points: 5000,
            }),
        ),
        property(StylePropId::HEIGHT, StyleValue::Length(1024)),
        dynamic,
    ])
    .unwrap();
    let bytes = compile_layout_plan(
        INTERIM_TEXT_PLAN,
        &text_opcode_table(),
        &[LayoutDescriptor {
            kind: LayoutKind::Text,
            parent: None,
            space: Constraints::new(12800, 6400),
            style: &style,
        }],
    )
    .unwrap();
    let mut s = CoreSession::new(3);
    s.boot_plan(&bytes).unwrap();
    let node = s.reader().node_at(0).unwrap();
    let initial = node.layout.unwrap();
    assert_eq!(
        initial.rect,
        Rect {
            x: 0,
            y: 0,
            width: 6336,
            height: 1024
        }
    );
    let held = s.reader();
    let rev = s.take_revision().unwrap();
    let encoded = rev.delta.encode().unwrap();
    assert_eq!(encoded[0], 4);
    s.acknowledge(rev.epoch).unwrap();
    s.turn(|t| {
        t.selector_state(node.id, StateChange::Focus(true))?;
        t.into_view(|q| {
            assert_eq!(q.layout(node.id)?.rect.height, 3200);
            Ok(())
        })
    })
    .unwrap();
    assert_eq!(held.get(node.id).unwrap().layout, Some(initial));
    let rev = s.take_revision().unwrap();
    assert_eq!(rev.delta.records().count(), 1);
    let encoded = rev.delta.encode().unwrap();
    assert_eq!(encoded[0], 5);
    // Header, text, parent handle, x, y, width, then height.
    let pos = 13 + "Hello world".len() + 8 + 12;
    assert_eq!(encoded[pos..pos + 4], 3200i32.to_le_bytes());
    #[cfg(debug_assertions)]
    assert_eq!(s.counters().published_bytes as usize, encoded.len() * 2 + 4);
    let epoch = s.reader().epoch();
    let mut bad = bytes.clone();
    let start = bad.windows(4).position(|m| m == b"SIR1").unwrap();
    bad[start + 3] = b'2';
    assert_eq!(
        s.reload_plan(&bad),
        Err(CoreVerdict::InvalidPlan(CoreFault::MalformedStyle))
    );
    assert_eq!(s.reader().epoch(), epoch);
    assert_eq!(observed(&s, node.id).rect.height, 3200);
}

#[test]
fn refused_query_restores_cache_and_next_ordinary_layout() {
    let mut s = CoreSession::new(1);
    let mut control = CoreSession::new(2);
    let (root, rows) = seeds::list(&mut s, 3);
    seeds::list(&mut control, 3);
    let before = s.reader();
    seeds::refuse(&mut s, rows[1], |_| {});
    #[cfg(debug_assertions)]
    assert!(s.layout_counters().rollback_records_replayed >= 3);
    assert_eq!(s.reader().epoch(), before.epoch());
    for id in [root, rows[0], rows[1], rows[2]] {
        assert_eq!(s.reader().get(id), before.get(id));
        assert_eq!(
            s.turn(|t| t.into_view(|q| q.layout(id))).unwrap(),
            observed(&control, id)
        );
        #[cfg(debug_assertions)]
        assert_eq!(s.layout_counters().nodes_measured, 0);
    }
    for engine in [&mut s, &mut control] {
        let pending = engine.take_revision().unwrap();
        engine.acknowledge(pending.epoch).unwrap();
        engine
            .turn(|t| t.set_text(rows[1], "longer than the available space"))
            .unwrap();
    }
    #[cfg(debug_assertions)]
    assert_eq!(s.layout_counters(), control.layout_counters());
    assert_eq!(
        s.take_revision().unwrap().delta.encode(),
        control.take_revision().unwrap().delta.encode()
    );
    assert_eq!(s.computed_style(rows[1]), control.computed_style(rows[1]));
}

#[test]
fn independent_detail_change_visits_no_covered_rows() {
    let mut s = CoreSession::new(4);
    let (_, rows) = seeds::list(&mut s, 10_000);
    let detail = s
        .turn(|t| {
            let root = t.layout_node(
                "",
                None,
                LayoutKind::Container,
                Constraints::new(1024, 2048),
                StyleSite::default(),
            )?;
            t.layout_node(
                "a",
                Some(root),
                LayoutKind::Text,
                Constraints::default(),
                StyleSite::default(),
            )
        })
        .unwrap();
    let before = observed(&s, rows[9999]);
    s.turn(|t| t.set_text(detail, "now wraps")).unwrap();
    #[cfg(debug_assertions)]
    {
        let counts = s.layout_counters();
        assert_eq!(
            (
                counts.nodes_measured,
                counts.containers_laid_out,
                counts.child_visits
            ),
            (2, 1, 1)
        );
    }
    assert_eq!(observed(&s, rows[9999]), before);
}

#[test]
fn outer_size_propagates_and_repositions_siblings() {
    let mut s = CoreSession::new(2);
    let (root, rows) = seeds::list(&mut s, 3);
    s.turn(|t| t.set_text(rows[1], "two\nlines")).unwrap();
    #[cfg(debug_assertions)]
    assert_eq!(s.layout_counters().containers_laid_out, 1);
    assert_eq!(observed(&s, root).rect.height, 4096);
    assert_eq!(observed(&s, rows[2]).rect.y, 3072);
    assert_eq!(observed(&s, rows[0]).rect.y, 0);
    s.turn(|t| t.constrain_root(root, Constraints::new(512, 5000)))
        .unwrap();
    assert_eq!(observed(&s, rows[1]).rect.height, 8192);
    assert_eq!(observed(&s, rows[2]).rect.y, 9216);
}

#[test]
fn intrinsic_horizontal_flex_uses_actual_content_constraints() {
    use std::{cell::RefCell, rc::Rc};
    struct Instrument(Rc<RefCell<Vec<i32>>>);
    impl GridMeasure for Instrument {
        fn measure(&self, text: &str, _: i32, width: i32) -> Result<Measurement, CoreFault> {
            self.0.borrow_mut().push(width);
            Ok(Measurement {
                width: text.len() as i32 * 64,
                height: 64,
                baseline: 48,
            })
        }
    }
    let calls = Rc::new(RefCell::new(Vec::new()));
    let mut s = CoreSession::with_text_measurer(7, Box::new(Grid(Instrument(calls.clone()))));
    let style = StyleSite::new(
        StyleIr::compile(&[
            property(StylePropId::DISPLAY, StyleValue::Display(Display::Flex)),
            property(StylePropId::PADDING, StyleValue::Length(64)),
            property(StylePropId::BORDER, StyleValue::Length(32)),
            property(StylePropId::HEIGHT, StyleValue::Length(512)),
            property(StylePropId::GAP, StyleValue::Length(16)),
            property(StylePropId::ALIGN, StyleValue::Align(Align::Center)),
        ])
        .unwrap(),
    );
    let (root, a, b) = s
        .turn(|t| {
            let root = t.layout_node(
                "",
                None,
                LayoutKind::Container,
                Constraints::new(1024, 2048),
                style,
            )?;
            Ok((
                root,
                t.layout_node(
                    "aa",
                    Some(root),
                    LayoutKind::Text,
                    Constraints::default(),
                    StyleSite::default(),
                )?,
                t.layout_node(
                    "b",
                    Some(root),
                    LayoutKind::Text,
                    Constraints::default(),
                    StyleSite::default(),
                )?,
            ))
        })
        .unwrap();
    assert_eq!(calls.borrow().as_slice(), [832, 832]);
    assert_eq!(
        observed(&s, a).rect,
        Rect {
            x: 96,
            y: 224,
            width: 128,
            height: 64
        }
    );
    assert_eq!(observed(&s, b).rect.x, 240);
    assert_eq!(observed(&s, root).baseline, 272);
    calls.borrow_mut().clear();
    s.turn(|t| t.set_text(a, "ab")).unwrap();
    assert_eq!(calls.borrow().as_slice(), [832]);
    #[cfg(debug_assertions)]
    assert!(seeds::isolated(s.layout_counters()));
}
#[test]
fn baseline_alone_crosses_the_boundary_and_reaches_the_host() {
    struct Font;
    impl GridMeasure for Font {
        fn measure(&self, text: &str, _: i32, _: i32) -> Result<Measurement, CoreFault> {
            Ok(Measurement {
                width: 512,
                height: 1024,
                baseline: if text == "a" { 640 } else { 720 },
            })
        }
    }
    let mut s = CoreSession::with_text_measurer(13, Box::new(Grid(Font)));
    let (root, rows) = seeds::list(&mut s, 3);
    let before = observed(&s, root);
    s.turn(|t| t.set_text(rows[0], "b")).unwrap();
    assert_eq!(observed(&s, root).rect, before.rect);
    assert_eq!((before.baseline, observed(&s, root).baseline), (640, 720));
    #[cfg(debug_assertions)]
    assert_eq!(s.layout_counters().containers_laid_out, 1);
}

#[test]
fn vertical_flex_compiles_gaps_and_hides_removed_flow_items() {
    let mut s = CoreSession::new(26);
    let column = StyleSite::new(
        StyleIr::compile(&[
            property(StylePropId::DISPLAY, StyleValue::Display(Display::Flex)),
            property(
                StylePropId::FLEX_DIRECTION,
                StyleValue::FlexDirection(FlexDirection::Column),
            ),
            property(StylePropId::ALIGN, StyleValue::Align(Align::End)),
            property(StylePropId::GAP, StyleValue::Length(128)),
        ])
        .unwrap(),
    );
    let item = StyleSite::new(
        StyleIr::compile(&[
            property(StylePropId::WIDTH, StyleValue::Percent(5000)),
            StyleRule {
                selector: Selector {
                    hover: true,
                    ..Selector::default()
                },
                ..property(StylePropId::DISPLAY, StyleValue::Display(Display::None))
            },
        ])
        .unwrap(),
    );
    let (a, b) = s
        .turn(|t| {
            let p = t.layout_node(
                "",
                None,
                LayoutKind::Container,
                Constraints::new(4096, 8192),
                column,
            )?;
            Ok((
                t.layout_node(
                    "a",
                    Some(p),
                    LayoutKind::Text,
                    Constraints::default(),
                    item.clone(),
                )?,
                t.layout_node("b", Some(p), LayoutKind::Text, Constraints::default(), item)?,
            ))
        })
        .unwrap();
    assert_eq!(
        observed(&s, b).rect,
        Rect {
            x: 2048,
            y: 1152,
            width: 2048,
            height: 1024
        }
    );
    s.turn(|t| t.selector_state(a, StateChange::Hover(true)))
        .unwrap();
    assert_eq!(observed(&s, a).display, Display::None);
    assert_eq!(observed(&s, b).rect.y, 0);
}

#[test]
fn refusal_restores_child_membership_selectors_and_slot_generation() {
    let mut s = CoreSession::new(4);
    let last = StyleSite::new(
        StyleIr::compile(&[StyleRule {
            selector: Selector {
                last_child: true,
                ..Selector::default()
            },
            ..property(StylePropId::COLOR, StyleValue::Color(99))
        }])
        .unwrap(),
    );
    let (root, rows) = seeds::list(&mut s, 2);
    s.turn(|t| t.set_layout_style(rows[1], last.clone()))
        .unwrap();
    let mut temporary = None;
    let result = s.turn(|t| {
        t.remove(rows[0])?;
        let id = t.layout_node(
            "c",
            Some(root),
            LayoutKind::Text,
            Constraints::default(),
            last.clone(),
        )?;
        temporary = Some(id);
        t.into_view(|q| {
            assert_ne!(q.computed_style(rows[1])?.color, 99);
            assert_eq!(q.layout(id)?.rect.y, 1024);
            Err::<(), _>(CoreFault::InvalidPlan)
        })
    });
    assert!(result.is_err());
    assert_eq!(s.computed_style(rows[1]).unwrap().color, 99);
    assert!(s.computed_style(temporary.unwrap()).is_none());
    let id = s
        .turn(|t| {
            t.layout_node(
                "d",
                Some(root),
                LayoutKind::Text,
                Constraints::default(),
                last,
            )
        })
        .unwrap();
    assert_eq!(Some(id), temporary);
    assert_eq!(observed(&s, id).rect.y, 2048);
    assert_ne!(observed(&s, rows[1]).color, 99);
}

#[test]
fn host_measurer_can_drop_a_retained_text_handle() {
    use exact_core::scene_delta::TextNode;
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
        time::Instant,
    };

    #[derive(Default)]
    struct HostState {
        retained: RefCell<Option<TextNode>>,
        calls: Cell<usize>,
        bytes: Cell<usize>,
    }
    struct Host(Rc<HostState>);
    impl GridMeasure for Host {
        fn measure(&self, text: &str, size: i32, width: i32) -> Result<Measurement, CoreFault> {
            drop(self.0.retained.borrow_mut().take());
            self.0.calls.set(self.0.calls.get() + 1);
            self.0.bytes.set(self.0.bytes.get() + text.len());
            Monospace.measure(text, size, width)
        }
    }

    for n in [10, 100] {
        let host = Rc::new(HostState::default());
        let mut s = CoreSession::with_text_measurer(1, Box::new(Grid(Host(host.clone()))));
        let (retained, leaf) = s
            .turn(|t| {
                let retained = t.create_text("retained")?;
                for _ in 1..n {
                    t.create_text("other")?;
                }
                let leaf = t.layout_node(
                    "before",
                    None,
                    LayoutKind::Text,
                    Constraints::new(64000, 64000),
                    StyleSite::default(),
                )?;
                Ok((retained, leaf))
            })
            .unwrap();
        let first = s.take_revision().unwrap();
        s.acknowledge(first.epoch).unwrap();
        *host.retained.borrow_mut() = s.reader().get(retained);
        assert!(host.retained.borrow().is_some());
        let before = (host.calls.get(), host.bytes.get());
        let start = Instant::now();
        s.turn(|t| t.set_text(leaf, "after")).unwrap();
        let elapsed = start.elapsed();
        assert_eq!(
            (host.calls.get() - before.0, host.bytes.get() - before.1),
            (1, 5)
        );
        println!("{n} retained rows, 1 measurement of 5 bytes in {elapsed:?}");
        assert!(host.retained.borrow().is_none());
        assert_eq!(s.reader().get(retained).unwrap().text, "retained");
        assert_eq!(s.reader().get(leaf).unwrap().text, "after");
        let second = s.take_revision().unwrap();
        assert_eq!(second.delta.records().count(), 1);
    }
}

#[test]
fn wide_flex_child_preserves_signed_right_edge_overflow() {
    use exact_core::scene_delta::NodeEdit;

    for (direction, x) in [(Direction::Ltr, 64), (Direction::Rtl, -320)] {
        let mut s = CoreSession::new(1);
        let row = StyleSite::new(
            StyleIr::compile(&[
                property(StylePropId::DISPLAY, StyleValue::Display(Display::Flex)),
                property(
                    StylePropId::FLEX_DIRECTION,
                    StyleValue::FlexDirection(FlexDirection::Row),
                ),
                property(StylePropId::DIRECTION, StyleValue::Direction(direction)),
                property(StylePropId::WIDTH, StyleValue::Length(640)),
                property(StylePropId::PADDING, StyleValue::Length(64)),
            ])
            .unwrap(),
        );
        let child = StyleSite::new(
            StyleIr::compile(&[property(StylePropId::WIDTH, StyleValue::Length(896))]).unwrap(),
        );
        let leaf = s
            .turn(|t| {
                let parent = t.layout_node(
                    "",
                    None,
                    LayoutKind::Container,
                    Constraints::new(640, 6400),
                    row,
                )?;
                t.layout_node(
                    "wide",
                    Some(parent),
                    LayoutKind::Text,
                    Constraints::default(),
                    child,
                )
            })
            .unwrap();
        assert_eq!(observed(&s, leaf).rect.x, x, "{direction:?}");
        let revision = s.take_revision().unwrap();
        let published = revision
            .delta
            .records()
            .find_map(|(edit, _)| match edit {
                NodeEdit::Created(node) if node.id == leaf => node.layout,
                _ => None,
            })
            .unwrap();
        assert_eq!(
            (published.rect.x, published.rect.width),
            (x, 896),
            "{direction:?}"
        );
    }
}

#[test]
fn oversized_rtl_column_honors_signed_cross_axis_alignment() {
    for (align, x) in [(Align::End, 0), (Align::Center, -20 * 64)] {
        let mut s = CoreSession::new(1);
        let column = StyleSite::new(
            StyleIr::compile(&[
                property(StylePropId::DISPLAY, StyleValue::Display(Display::Flex)),
                property(
                    StylePropId::FLEX_DIRECTION,
                    StyleValue::FlexDirection(FlexDirection::Column),
                ),
                property(
                    StylePropId::DIRECTION,
                    StyleValue::Direction(Direction::Rtl),
                ),
                property(StylePropId::ALIGN, StyleValue::Align(align)),
            ])
            .unwrap(),
        );
        let child = StyleSite::new(
            StyleIr::compile(&[property(StylePropId::WIDTH, StyleValue::Length(140 * 64))])
                .unwrap(),
        );
        let leaf = s
            .turn(|t| {
                let parent = t.layout_node(
                    "",
                    None,
                    LayoutKind::Container,
                    Constraints::new(100 * 64, 100 * 64),
                    column,
                )?;
                t.layout_node(
                    "wide",
                    Some(parent),
                    LayoutKind::Text,
                    Constraints::default(),
                    child,
                )
            })
            .unwrap();
        assert_eq!(observed(&s, leaf).rect.x, x, "{align:?}");
    }
}

#[test]
fn inherited_font_changes_within_one_grid_unit_remeasure_and_rollback() {
    let mut inputs = SessionInputs::from(1);
    inputs.measure = Some(std::rc::Rc::new(|r: &TextRequest<'_>| {
        [r.size, r.size, r.size]
    }));
    let mut s = inputs.session();
    let site = |factor: f32| {
        StyleSite::new(
            StyleIr::compile(&[property(
                StylePropId::FONT_SIZE,
                StyleValue::Factor(factor.to_bits()),
            )])
            .unwrap(),
        )
    };
    let (root, text) = s
        .turn(|turn| {
            let root = turn.layout_node(
                "",
                None,
                LayoutKind::Container,
                Constraints::new(20480, 40960),
                site(1.00001),
            )?;
            let text = turn.layout_node(
                "label",
                Some(root),
                LayoutKind::Text,
                Constraints::default(),
                StyleSite::default(),
            )?;
            Ok((root, text))
        })
        .unwrap();
    let held = s.reader();
    let before = observed(&s, text);
    s.turn(|turn| turn.set_layout_style(root, site(1.00002)))
        .unwrap();
    let after = observed(&s, text);
    assert_eq!(before.font_size, after.font_size);
    assert_eq!(before.points()[3], 16. * 1.00001);
    assert_eq!(after.points()[3], 16. * 1.00002);
    assert_eq!(held.get(text).unwrap().layout, Some(before));
    let refused = s.turn(|turn| {
        turn.set_layout_style(root, site(1.00003))?;
        turn.into_view(|q| {
            q.layout(text)?;
            Err::<(), _>(CoreFault::BudgetExceeded)
        })
    });
    assert!(refused.is_err());
    assert_eq!(observed(&s, text), after);
}
