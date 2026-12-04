use super::cost_probe::{children, style, t, text, view};
use crate::{
    Kernel, MonospaceMeasurer, Offer, Op, PropId, StyleId, TextMeasureRequest, TextMeasurer,
    TextMetrics,
};
use std::{cell::Cell, rc::Rc, time::Instant};

#[path = "button_edits.rs"]
mod button_edits;
#[path = "button_findings.rs"]
mod button_findings;

struct Count(Rc<Cell<usize>>);
impl TextMeasurer for Count {
    fn measure(&mut self, request: &TextMeasureRequest<'_>) -> TextMetrics {
        self.0.set(self.0.get() + 1);
        MonospaceMeasurer::default().measure(request)
    }
}

fn set_text(id: u32, value: &str) -> Op {
    Op::SetProp {
        id,
        prop: PropId::Text,
        value: value.into(),
    }
}

#[test]
fn one_equal_size_text_edit_bounds_measurement_and_frame_writes() {
    let mut failures = Vec::new();
    for n in [8, 64, 512] {
        let mut ops = vec![
            view(1),
            style(
                1,
                &[
                    (StyleId::Display, t("flex")),
                    (StyleId::FlexDirection, t("column")),
                ],
            ),
        ];
        let rows: Vec<_> = (2..2 + n).collect();
        let leaf = rows[n as usize / 2] + n;
        for &row in &rows {
            ops.push(view(row));
            ops.extend(text(row + n, "note 0"));
            ops.push(children(row, vec![row + n]));
        }
        ops.extend([children(1, rows), Op::AttachRoot { id: 1 }]);
        let calls = Rc::new(Cell::new(0));
        let mut kernel = Kernel::new(Box::new(Count(calls.clone())));
        let offer = Offer::definite(320., 800.);
        kernel.apply(0, 1, &ops).unwrap();
        kernel.set_size_cache_policy(super::SizeCachePolicy::All);
        kernel.compute_layout(1, offer).unwrap();
        let before = kernel.tree().work;
        let mirrored = kernel.tree().probes.mirrored;
        calls.set(0);
        kernel.apply(0, 2, &[set_text(leaf, "note 1")]).unwrap();
        let time = Instant::now();
        let receipt = kernel.compute_layout(1, offer).unwrap();
        let elapsed = time.elapsed();
        let tree = kernel.tree();
        let record = (
            tree.probes.mirrored - mirrored,
            tree.probes.cleared,
            calls.get(),
            tree.work.1 - before.1,
            kernel.size_cache_counts().computed,
            tree.work.0 - before.0,
            receipt.changed.len(),
            receipt.updated.len(),
        );
        eprintln!(
            "{n}: (mirrored, cleared, measured, leaf entries, size computations, frame writes, changed, updated) = {record:?} in {elapsed:?}"
        );
        // One edited leaf. Its path has three nodes; publication may write
        // that path. The sole retained offer reaches the text host once.
        let (mirror, clear, measure, leaves, sizes, writes, changed, updated) = record;
        if mirror != 0
            || clear != 0
            || measure != 1
            || leaves != 0
            || sizes != 0
            || writes > 3
            || changed != 0
            || updated != 0
        {
            failures.push(n);
        }
    }
    assert!(
        failures.is_empty(),
        "work escaped the edited path: {failures:?}"
    );
}

#[derive(Clone, Copy, Debug)]
enum Seed {
    NeverDirtyParent,
    SkipParentWithCleanChild,
}

fn tree_shape(case: usize) -> Vec<Op> {
    use StyleId::*;
    let mut ops = vec![view(1), view(2), view(3), view(4)];
    ops.extend(text(5, "same width"));
    ops.extend(text(6, "peer"));
    ops.extend([
        style(1, &[(Display, t("flex")), (FlexDirection, t("column"))]),
        style(2, &[(Width, crate::StyleValue::Percent(80.))]),
        style(3, &[(Display, t("flex")), (AlignItems, t("baseline"))]),
        style(6, &[(FontSize, crate::StyleValue::Number(10.))]),
        children(1, vec![2, 4]),
        children(2, vec![3]),
        children(3, vec![5, 6]),
        Op::AttachRoot { id: 1 },
    ]);
    match case % 7 {
        0 => ops.push(style(3, &[(Display, t("block")), (Width, t("100px"))])),
        1 => ops.push(style(
            6,
            &[
                (Width, crate::StyleValue::Percent(50.)),
                (FlexGrow, crate::StyleValue::Number(1.)),
            ],
        )),
        2 => ops.push(style(
            3,
            &[
                (Display, t("grid")),
                (GridTemplateColumns, t("min-content 1fr")),
            ],
        )),
        3 => ops.push(style(
            3,
            &[
                (Display, t("grid")),
                (GridTemplateColumns, t("max-content 1fr")),
            ],
        )),
        4 => ops.push(style(2, &[(OverflowY, t("scroll"))])),
        5 => ops.extend([
            style(3, &[(PositionType, t("relative"))]),
            style(6, &[(PositionType, t("absolute")), (Bottom, t("0px"))]),
        ]),
        _ => {}
    }
    ops
}

fn settle_oracle(seed: Option<Seed>) -> Result<usize, String> {
    let mut compared = 0;
    for case in 0..28 {
        let offer = Offer::definite(128. + (case / 7) as f32 * 21., 240.);
        let authored = tree_shape(case);
        let mut history = Vec::new();
        let mut live = Kernel::with_monospace();
        live.apply(0, 1, &authored).unwrap();
        live.compute_layout(1, offer).unwrap();
        let edits = [
            vec![set_text(5, "text width")],
            vec![set_text(
                5,
                "more words that must wrap onto many more lines in the box",
            )],
            vec![style(5, &[(StyleId::FontSize, t("31px"))])],
            vec![
                Op::CreateView {
                    id: 7,
                    node_type: crate::NodeType::Text,
                },
                set_text(7, "inserted"),
                children(3, vec![5, 7, 6]),
            ],
            vec![children(3, vec![5, 6]), Op::DestroyView { id: 7 }],
        ];
        for (step, edit) in edits.into_iter().enumerate() {
            live.apply(0, step as u64 + 2, &edit).unwrap();
            if step == 1 {
                let leaf = live
                    .arena()
                    .taffy(live.arena().slot_of(5).unwrap())
                    .unwrap();
                let tree = live.tree_mut();
                if let Some(seed) = seed {
                    let skip = match seed {
                        Seed::NeverDirtyParent => true,
                        Seed::SkipParentWithCleanChild => {
                            let parent = tree.taffy.parent(leaf).unwrap();
                            use crate::solver::TraversePartialTree;
                            tree.taffy
                                .child_ids(parent)
                                .any(|n| n != leaf && !tree.is_dirty(n))
                        }
                    };
                    if skip {
                        assert_eq!(tree.deferred.remove(&leaf), Some(false));
                        tree.taffy.mark_dirty_to(leaf, leaf);
                    }
                }
            }
            live.compute_layout(1, offer).unwrap();

            // Replay into an empty kernel, including creation and removal.
            history.push(edit);
            let mut fresh = Kernel::with_monospace();
            fresh.apply(0, 1, &authored).unwrap();
            for (i, edit) in history.iter().enumerate() {
                fresh.apply(0, i as u64 + 2, edit).unwrap();
            }
            fresh.compute_layout(1, offer).unwrap();
            assert_eq!(live.live_count(), fresh.live_count());
            for slot in live.arena().iter_live() {
                let id = live.arena().local_id(slot);
                let a = live.node(id).unwrap();
                let b = fresh.node(id).unwrap();
                if !a.frame.bits_eq(b.frame) || a.arena.content(a.slot) != b.arena.content(b.slot) {
                    return Err(format!(
                        "case {case} step {step} view {id}: {:?} != {:?}",
                        a.frame, b.frame
                    ));
                }
            }
            compared += 1;
        }
    }
    Ok(compared)
}

#[test]
fn incremental_edits_match_a_fresh_kernel() {
    assert_eq!(settle_oracle(None), Ok(140));
}

#[test]
fn the_fresh_oracle_refuses_both_wrong_parent_skips() {
    for seed in [Seed::NeverDirtyParent, Seed::SkipParentWithCleanChild] {
        let refusal = settle_oracle(Some(seed)).expect_err("seed must change geometry");
        assert!(refusal.starts_with("case 0 step 1"), "{seed:?}: {refusal}");
        eprintln!("{seed:?} refused: {refusal}");
    }
}

fn native_fallback_work(seed: bool) -> Vec<u32> {
    let mut failures = Vec::new();
    for n in [8, 64, 512] {
        let mut ops = vec![
            view(1),
            style(
                1,
                &[
                    (StyleId::Display, t("flex")),
                    (StyleId::FlexDirection, t("column")),
                ],
            ),
        ];
        let rows: Vec<_> = (2..2 + n).collect();
        for &row in &rows {
            ops.push(Op::CreateView {
                id: row,
                node_type: crate::NodeType::Control,
            });
            ops.push(Op::SetProp {
                id: row,
                prop: PropId::Type,
                value: "button".into(),
            });
            ops.extend(text(row + n, "note 0"));
            ops.push(children(row, vec![row + n]));
        }
        let retained = if seed { rows.clone() } else { Vec::new() };
        let leaf = rows[n as usize / 2] + n;
        ops.extend([children(1, rows), Op::AttachRoot { id: 1 }]);
        let mut kernel = Kernel::with_monospace();
        kernel.apply(0, 1, &ops).unwrap();
        kernel.set_size_cache_policy(super::SizeCachePolicy::All);
        let offer = Offer::definite(320., 800.);
        kernel.compute_layout(1, offer).unwrap();
        let before = kernel.tree().work;
        let mirrored = kernel.tree().probes.mirrored;
        kernel.apply(0, 2, &[set_text(leaf, "note 1")]).unwrap();
        for id in retained {
            let node = kernel
                .arena()
                .taffy(kernel.arena().slot_of(id).unwrap())
                .unwrap();
            kernel.tree_mut().mark_dirty(node);
        }
        let time = Instant::now();
        let receipt = kernel.compute_layout(1, offer).unwrap();
        let elapsed = time.elapsed();
        let tree = kernel.tree();
        let record = (
            tree.probes.mirrored - mirrored,
            tree.probes.cleared,
            tree.probes.button_probes,
            tree.work.1 - before.1,
            kernel.size_cache_counts().computed,
            tree.work.0 - before.0,
            receipt.changed.len(),
            receipt.updated.len(),
        );
        eprintln!("{n} native: (mirrored, cleared, button probes, leaf entries, size computations, frame writes, changed, updated) = {record:?} in {elapsed:?}");
        let (_, clear, _, leaves, sizes, _, changed, updated) = record;
        if clear != 0 || leaves != 0 || sizes != 0 || changed != 0 || updated != 0 {
            failures.push(n);
        }
    }
    failures
}

#[test]
fn declined_native_measurements_do_not_clear_layout_caches() {
    assert!(native_fallback_work(false).is_empty());
}

#[test]
fn the_work_check_refuses_discarding_every_fallback_answer() {
    assert_eq!(native_fallback_work(true), [8, 64, 512]);
}

#[test]
fn an_equal_size_baseline_change_still_moves_the_aligned_sibling() {
    struct Baselines;
    impl TextMeasurer for Baselines {
        fn measure(&mut self, request: &TextMeasureRequest<'_>) -> TextMetrics {
            let mut metrics = MonospaceMeasurer::default().measure(request);
            if request.runs[0].text == "text width" {
                metrics.first_baseline = Some(24.0);
            }
            metrics
        }
    }
    let offer = Offer::definite(320., 800.);
    let ops = tree_shape(6);
    let mut live = Kernel::new(Box::new(Baselines));
    live.apply(0, 1, &ops).unwrap();
    live.compute_layout(1, offer).unwrap();
    let before = live.node(6).unwrap().frame;
    let edit = [set_text(5, "text width")];
    live.apply(0, 2, &edit).unwrap();
    live.compute_layout(1, offer).unwrap();
    let mut fresh = Kernel::new(Box::new(Baselines));
    fresh.apply(0, 1, &ops).unwrap();
    fresh.apply(0, 2, &edit).unwrap();
    fresh.compute_layout(1, offer).unwrap();
    let after = live.node(6).unwrap().frame;
    assert_ne!(before.y.to_bits(), after.y.to_bits());
    super::assert_same(&live, &fresh);
}

#[test]
fn a_host_can_answer_after_using_the_native_button_fallback() {
    use crate::{ButtonMeasure, ButtonMeasureRequest};
    struct Late(Rc<Cell<bool>>);
    impl TextMeasurer for Late {
        fn measure(&mut self, request: &TextMeasureRequest<'_>) -> TextMetrics {
            MonospaceMeasurer::default().measure(request)
        }
        fn button_measure(&mut self, _: &ButtonMeasureRequest) -> Option<ButtonMeasure> {
            self.0.get().then_some(ButtonMeasure {
                width: 120.0,
                height: 73.0,
                provisional: false,
            })
        }
    }
    let ready = Rc::new(Cell::new(false));
    let mut k = Kernel::new(Box::new(Late(ready.clone())));
    let offer = Offer::definite(320.0, 800.0);
    let mut ops = vec![
        view(1),
        Op::CreateView {
            id: 2,
            node_type: crate::NodeType::Control,
        },
        Op::SetProp {
            id: 2,
            prop: PropId::Type,
            value: "button".into(),
        },
    ];
    ops.extend(text(3, "note 0"));
    ops.extend([
        children(1, vec![2]),
        children(2, vec![3]),
        Op::AttachRoot { id: 1 },
    ]);
    k.apply(0, 1, &ops).unwrap();
    k.compute_layout(1, offer).unwrap();
    assert_eq!(k.node(2).unwrap().frame.height, 34.0);
    ready.set(true);
    k.apply(0, 2, &[set_text(3, "note 1")]).unwrap();
    k.compute_layout(1, offer).unwrap();
    assert_eq!(k.node(2).unwrap().frame.height, 73.0);
    ready.set(false);
    k.apply(0, 3, &[set_text(3, "note 2")]).unwrap();
    k.compute_layout(1, offer).unwrap();
    assert_eq!(k.node(2).unwrap().frame.height, 34.0);
}

#[test]
fn a_refused_edit_and_an_aborted_measure_leave_published_geometry_as_it_was() {
    struct Invalid(Rc<Cell<bool>>);
    impl TextMeasurer for Invalid {
        fn measure(&mut self, request: &TextMeasureRequest<'_>) -> TextMetrics {
            let mut metrics = MonospaceMeasurer::default().measure(request);
            if self.0.get() && request.runs[0].text == "text width" {
                metrics.height = f32::NAN;
            }
            metrics
        }
    }
    let invalid = Rc::new(Cell::new(false));
    let mut k = Kernel::new(Box::new(Invalid(invalid.clone())));
    let offer = Offer::definite(128., 240.);
    k.apply(0, 1, &tree_shape(0)).unwrap();
    k.compute_layout(1, offer).unwrap();
    let before = k.node(5).unwrap().frame;
    let serial = k.publication_serial();
    let edit = set_text(5, "text width");
    assert!(k
        .apply(0, 2, &[edit.clone(), set_text(99, "missing")])
        .is_err());
    assert_eq!(
        k.node(5).unwrap().props.str(PropId::Text),
        Some("same width")
    );
    assert!(!k.needs_layout(1, offer).unwrap());
    assert!(before.bits_eq(k.node(5).unwrap().frame));
    k.apply(0, 3, &[edit]).unwrap();
    invalid.set(true);
    assert!(matches!(
        k.compute_layout(1, offer),
        Err(crate::KernelError::Layout(
            crate::LayoutError::InvalidTextMetrics(5)
        ))
    ));
    assert!(before.bits_eq(k.node(5).unwrap().frame));
    assert_eq!(k.publication_serial(), serial);
    invalid.set(false);
    k.compute_layout(1, offer).unwrap();
    let mut fresh = k.rehydrate(Box::new(Invalid(invalid)));
    fresh.compute_layout(1, offer).unwrap();
    super::assert_same(&k, &fresh);
}

#[test]
fn an_invalid_baseline_cannot_match_an_absent_baseline() {
    struct BadBaseline;
    impl TextMeasurer for BadBaseline {
        fn measure(&mut self, request: &TextMeasureRequest<'_>) -> TextMetrics {
            let mut metrics = MonospaceMeasurer::default().measure(request);
            metrics.first_baseline =
                (request.runs[0].text == "note 1").then(|| f32::from_bits(u32::MAX));
            metrics
        }
    }
    let mut k = Kernel::new(Box::new(BadBaseline));
    let mut ops = vec![
        view(1),
        view(2),
        style(
            1,
            &[
                (StyleId::Display, t("flex")),
                (StyleId::FlexDirection, t("column")),
            ],
        ),
    ];
    ops.extend(text(3, "note 0"));
    ops.extend([
        children(1, vec![2]),
        children(2, vec![3]),
        Op::AttachRoot { id: 1 },
    ]);
    let offer = Offer::definite(320., 800.);
    k.apply(0, 1, &ops).unwrap();
    k.compute_layout(1, offer).unwrap();
    k.apply(0, 2, &[set_text(3, "note 1")]).unwrap();
    assert!(matches!(
        k.compute_layout(1, offer),
        Err(crate::KernelError::Layout(
            crate::LayoutError::InvalidTextMetrics(3)
        ))
    ));
}

#[path = "request_tests.rs"]
mod request_tests;
