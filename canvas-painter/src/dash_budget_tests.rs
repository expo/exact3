use super::*;
use crate::dash_double::{COVERS_NOTHING, Counting, REFUSES};
use exact_canvas::list::Writer;

fn callback(cx: &mut Context, records: &[(Op, &[f64])]) -> Result<PaintList, CanvasError> {
    let mut writer = Writer::new();
    for &(op, operands) in records {
        writer.op(op, operands);
    }
    cx.translate(&[&writer.finish()])
}

#[test]
fn pattern_entries_are_charged_before_their_operands_are_read() {
    let mut cx = Context::new([32; 2]).unwrap().with_dashes(COVERS_NOTHING);
    cx.retained = RECORDING_POINTS - 999;
    let mut lengths = [1.; 1000];
    lengths[999] = f64::NAN;
    assert_eq!(
        callback(&mut cx, &[(Op::LineDash, &lengths)]).unwrap_err(),
        CanvasError::Exhausted("dash lengths")
    );
    assert!(cx.state.dash.is_none());
}

#[test]
fn saves_share_a_dash_and_replaced_patterns_release_their_charge() {
    let mut cx = Context::new([32; 2]).unwrap().with_dashes(COVERS_NOTHING);
    cx.retained = RECORDING_POINTS - 1500;
    let lengths = [1.; 1000];
    callback(
        &mut cx,
        &[(Op::LineDash, &lengths), (Op::Save, &[]), (Op::Save, &[])],
    )
    .unwrap();
    // Two saves of one pattern leave 500 entries for another.
    callback(&mut cx, &[(Op::LineDash, &[2.; 500])]).unwrap();
    assert_eq!(
        callback(&mut cx, &[(Op::LineDash, &[3., 3.])]).unwrap_err(),
        CanvasError::Exhausted("dash lengths")
    );
    callback(&mut cx, &[(Op::Restore, &[])]).unwrap();
    callback(&mut cx, &[(Op::LineDash, &[2.; 500])]).unwrap();
    callback(&mut cx, &[(Op::Reset, &[])]).unwrap();
    callback(&mut cx, &[(Op::LineDash, &[1.; 1500])]).unwrap();
}

#[test]
fn an_over_budget_stroke_leaves_the_callback_unpublished() {
    let mut cx = Context::new([64; 2]).unwrap().with_dashes(REFUSES);
    let bad = [
        (Op::LineDash, &[0.001, 0.001][..]),
        (Op::MoveTo, &[0., 16.]),
        (Op::LineTo, &[1_000_000., 16.]),
        (Op::Stroke, &[]),
    ];
    assert_eq!(
        callback(&mut cx, &bad).unwrap_err(),
        CanvasError::Unsupported("setLineDash stroke complexity")
    );
    assert!(cx.state.dash.is_none());
    assert_eq!(cx.state.dash_points, 0);
    assert!(cx.current.verbs.is_empty());
}

/// A context made without the dash unit refuses a pattern by name, changes
/// nothing, and takes the empty list, which sets none.
#[test]
fn seeded_a_context_without_the_dash_unit_refuses_a_pattern_by_name() {
    let mut cx = Context::new([32; 2]).unwrap();
    let refusal = callback(&mut cx, &[(Op::LineDash, &[4., 2.])]).unwrap_err();
    assert_eq!(
        refusal,
        CanvasError::Unsupported("setLineDash without the dash unit")
    );
    assert_eq!(
        refusal.to_string(),
        "painter does not support setLineDash without the dash unit"
    );
    assert!(cx.state.dash.is_none() && cx.state.dash_points == 0);
    let solid = [
        (Op::LineDash, &[][..]),
        (Op::LineDashOffset, &[3.]),
        (Op::MoveTo, &[2., 4.]),
        (Op::LineTo, &[30., 4.]),
        (Op::Stroke, &[]),
    ];
    assert!(callback(&mut cx, &solid).is_ok());
    // With the unit the same list is a pattern.
    let mut dashed = Context::new([32; 2]).unwrap().with_dashes(COVERS_NOTHING);
    callback(&mut dashed, &[(Op::LineDash, &[4., 2.])]).unwrap();
    assert!(dashed.state.dash.is_some());
}

/// One stroke call asks its pattern for one cut, whatever is drawn from it:
/// the shape and its shadow are two outlines of the one centreline, so the
/// stroke's transitions are counted once. Two cuts took a line of 140,000
/// units under `[1, 1]` through 280,000 transitions, past the 262,144 one
/// stroke may take. Seed: a second cut for the shadow.
#[test]
fn seeded_a_stroke_and_its_shadow_are_made_from_one_cut() {
    let counting: &'static Counting = Box::leak(Box::default());
    let mut cx = Context::new([64; 2]).unwrap().with_dashes(counting);
    let path: &[(Op, &[f64])] = &[
        (Op::BeginPath, &[]),
        (Op::MoveTo, &[2., 16.]),
        (Op::LineTo, &[60., 16.]),
        (Op::Stroke, &[]),
    ];
    let rectangle: &[(Op, &[f64])] = &[(Op::StrokeRect, &[8., 8., 40., 24.])];
    for (name, draw) in [("stroke", path), ("strokeRect", rectangle)] {
        for (shadow, outlines) in [(0., 1), (1., 2)] {
            let mut records: Vec<(Op, &[f64])> = vec![(Op::LineDash, &[4., 2.])];
            let (colour, offset) = ([0., 0., 0., shadow], [0., 1.]);
            records.extend([
                (Op::ShadowColor, &colour[..]),
                (Op::ShadowOffset, &offset[..]),
            ]);
            records.extend(draw);
            let before = counting.cuts();
            let painted = callback(&mut cx, &records).unwrap();
            let drawn = painted
                .0
                .iter()
                .filter(|c| matches!(c, PainterCommand::Draw { .. }))
                .count();
            assert_eq!(drawn, outlines, "{name}, shadow {shadow}");
            assert_eq!(counting.cuts() - before, 1, "{name}, shadow {shadow}");
        }
    }
}

/// A dashed stroke is cut in the author's user space, which a translation
/// moves, so its held outline answers to the translation it was cut under:
/// the same path stroked again is cut again where the translation changed
/// and not where it did not. A solid stroke is made without the
/// translation and is held across it. Four strokes, two translations: two
/// cuts. Seed: a held outline that does not answer to it, one cut.
#[test]
fn seeded_a_dashed_stroke_is_cut_again_where_the_translation_moved() {
    let counting: &'static Counting = Box::leak(Box::default());
    let mut cx = Context::new([64; 2]).unwrap().with_dashes(counting);
    let records: &[(Op, &[f64])] = &[
        (Op::LineDash, &[4., 2.]),
        (Op::BeginPath, &[]),
        (Op::MoveTo, &[2., 16.]),
        (Op::LineTo, &[60., 16.]),
        (Op::Stroke, &[]),
        (Op::Stroke, &[]),
        (Op::SetTransform, &[1., 0., 0., 1., 1., 0.]),
        (Op::Stroke, &[]),
        (Op::Stroke, &[]),
    ];
    callback(&mut cx, records).unwrap();
    assert_eq!(counting.cuts(), 2);
    let solid = callback(&mut cx, &records[1..]).unwrap();
    let outlines = solid.0.iter().filter_map(|c| match c {
        PainterCommand::Draw { path, .. } => Some(Arc::as_ptr(path)),
        _ => None,
    });
    let outlines: Vec<_> = outlines.collect();
    assert_eq!(outlines.len(), 4);
    assert!(outlines.iter().all(|o| *o == outlines[0]), "{outlines:?}");
}
