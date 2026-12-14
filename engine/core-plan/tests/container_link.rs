//! A selected layout driver owns tree layout, enforces isolation across roots,
//! propagates refusals cleanly, and restores state on rollback.
use exact_core::{
    layout_seam::{Constraints, LayoutDelta, LayoutDriver, LayoutFlush, LayoutKind, TextSource},
    style_ir::*,
    CoreFault, CoreSession, SlotId,
};

struct RefusingDriver;
impl LayoutDriver for RefusingDriver {
    fn set_root_font(
        &mut self,
        _: exact_core::style_ir::BodyFont,
    ) -> Result<bool, exact_core::CoreFault> {
        Ok(false)
    }
    fn set_text_source(&mut self, _: &TextSource) {}

    fn retire(self: Box<Self>) -> exact_core::layout_seam::LayoutRetirement {
        Box::new(|| true)
    }

    fn begin(&mut self) {}
    fn commit(&mut self) -> bool {
        true
    }
    fn rollback(&mut self) -> Option<u64> {
        Some(0)
    }
    fn mount(
        &mut self,
        _: SlotId,
        _: Option<SlotId>,
        _: LayoutKind,
        _: &ComputedStyle,
        _: &str,
        _: Option<Constraints>,
    ) -> Result<bool, CoreFault> {
        Ok(true)
    }
    fn unmount(&mut self, _: SlotId) -> Result<bool, CoreFault> {
        Ok(true)
    }
    fn place_before(&mut self, _: SlotId, _: SlotId, _: Option<SlotId>) -> Result<(), CoreFault> {
        Ok(())
    }
    fn set_style(&mut self, _: SlotId, _: &ComputedStyle) -> Result<(), CoreFault> {
        Ok(())
    }
    fn set_text(&mut self, _: SlotId, _: &str) -> Result<bool, CoreFault> {
        Ok(true)
    }
    fn set_kind(&mut self, _: SlotId, _: LayoutKind) -> Result<(), CoreFault> {
        Ok(())
    }
    fn constrain_root(&mut self, _: SlotId, _: Constraints) -> Result<(), CoreFault> {
        Ok(())
    }
    fn flush<'a>(
        &'a mut self,
        _: &'a TextSource,
        _: &'a mut dyn FnMut(LayoutDelta) -> Result<(), CoreFault>,
    ) -> LayoutFlush<'a> {
        Box::pin(async move { Err(CoreFault::StepBudgetExceeded) })
    }
}

fn refusing_driver() -> Box<dyn LayoutDriver> {
    Box::new(RefusingDriver)
}

#[test]
fn a_container_calls_its_selected_solver_and_propagates_a_refusal() {
    let plan = contract::compile(
        "component App\n  view\n    row width=100\n      view width=40\n      view width=30\n",
    )
    .unwrap();
    let mut links = exact_core_link::DYNAMIC;
    assert!(exact_core_link::emit(&plan)
        .unwrap()
        .contains("exact_core_layout::driver_rows_without_inline"));
    links.layout = None;
    assert_eq!(
        links
            .admit(&plan)
            .unwrap()
            .missing
            .get("layout.container-unlinked"),
        Some(&1)
    );
    links.layout = Some(refusing_driver);
    let result = exact_core_plan::boot_selected(
        &plan,
        1,
        Constraints::new(6400, 6400),
        "/",
        0.,
        links.in_column(exact_core_plan::StyleColumn::Web),
    );
    assert!(result.err().unwrap().contains("StepBudgetExceeded"));
}

#[cfg(debug_assertions)]
#[test]
fn one_leaf_size_edit_touches_one_context_and_restores_on_refusal() {
    use FlexDirection::{Column, Row};
    use LayoutKind::{Container, Scroll, Text};
    for (case, direction, root_kind, leaf_kind, wrap) in [
        ("block", None, Container, Container, false),
        ("row", Some(Row), Container, Container, false),
        ("column", Some(Column), Container, Container, false),
        ("wrap", Some(Row), Container, Container, true),
        ("text", Some(Row), Container, Text, false),
        ("scroll", None, Scroll, Container, false),
    ] {
        for n in [8, 64] {
            let mut session = CoreSession::new(1);
            session.set_layout_factory(Some(exact_core_layout::driver_all_without_inline));
            let leaves = session
                .turn(|turn| {
                    (0..n)
                        .map(|_| {
                            let root = turn.layout_node(
                                "",
                                None,
                                root_kind,
                                Constraints::new(6400, 6400),
                                StyleSite::default(),
                            )?;
                            if let Some(direction) = direction {
                                for (prop, value) in [
                                    (StylePropId::DISPLAY, StyleValue::Display(Display::Flex)),
                                    (
                                        StylePropId::FLEX_DIRECTION,
                                        StyleValue::FlexDirection(direction),
                                    ),
                                ] {
                                    turn.set_style_value(
                                        root,
                                        prop,
                                        Some(StyleOperand::Value(value)),
                                    )?;
                                }
                            }
                            if wrap {
                                turn.set_style_value(
                                    root,
                                    StylePropId::WRAP,
                                    Some(StyleOperand::Value(StyleValue::Keyword(1))),
                                )?;
                            }
                            turn.layout_node(
                                if leaf_kind == Text { "one word" } else { "" },
                                Some(root),
                                leaf_kind,
                                Constraints::default(),
                                StyleSite::default(),
                            )
                        })
                        .collect::<Result<Vec<_>, _>>()
                })
                .unwrap();
            let initial = session.take_revision().unwrap();
            session.acknowledge(initial.epoch).unwrap();
            let edit = |t: &mut exact_core::Turn<'_>, id, size| {
                t.set_style_value(
                    id,
                    StylePropId::HEIGHT,
                    Some(StyleOperand::Value(StyleValue::Length(size))),
                )
            };
            let leaf = leaves[n / 2];
            let initial_height = session
                .reader()
                .get(leaf)
                .unwrap()
                .layout
                .unwrap()
                .rect
                .height;
            let failed = session.turn(|t| {
                edit(t, leaf, 100)?;
                t.into_view(|q| {
                    assert_eq!(q.layout(leaf)?.rect.height, 100);
                    Ok(())
                })?;
                Err::<(), _>(CoreFault::StepBudgetExceeded)
            });
            assert!(failed.is_err());
            assert_eq!(
                session
                    .reader()
                    .get(leaf)
                    .unwrap()
                    .layout
                    .unwrap()
                    .rect
                    .height,
                initial_height,
                "{case} n={n}"
            );
            session.turn(|t| edit(t, leaf, 1280)).unwrap();
            let c = session.layout_counters();
            assert_eq!(c.containers_laid_out, 1, "{case} n={n}: {c:?}");
            assert!(c.solver_work <= 128, "{case} n={n}: {c:?}");
            assert_eq!(
                session
                    .reader()
                    .get(leaf)
                    .unwrap()
                    .layout
                    .unwrap()
                    .rect
                    .height,
                1280
            );
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn host_measurements_and_solver_questions_stay_linear_in_row_items() {
    for n in [4usize, 32] {
        let mut session = CoreSession::new(1);
        session.set_layout_factory(Some(exact_core_layout::driver_all_without_inline));
        session
            .turn(|t| {
                let row = t.layout_node(
                    "",
                    None,
                    LayoutKind::Container,
                    Constraints::new(64000, 6400),
                    StyleSite::new(
                        StyleIr::compile(&[StyleRule {
                            selector: Selector::default(),
                            specificity: 1,
                            order: 0,
                            property: StylePropId::DISPLAY,
                            operand: StyleOperand::Value(StyleValue::Display(Display::Flex)),
                        }])
                        .unwrap(),
                    ),
                )?;
                for i in 0..n {
                    t.layout_node(
                        &format!("item {i}"),
                        Some(row),
                        LayoutKind::Text,
                        Constraints::default(),
                        StyleSite::default(),
                    )?;
                }
                Ok(())
            })
            .unwrap();
        let c = session.layout_counters();
        assert!(
            c.host_measurements <= 4 * n as u64 + 1
                && c.solver_questions <= 4 * n as u64
                && c.solver_work <= 24 * n as u64,
            "n={n}: {c:?}"
        );
    }
}
