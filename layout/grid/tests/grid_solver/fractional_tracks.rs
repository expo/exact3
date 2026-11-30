use super::*;

fn widths(available_units: i32, minima: &[i32], factors: &[f32]) -> Vec<i32> {
    let columns = minima
        .iter()
        .zip(factors)
        .map(|(&minimum, &factor)| {
            GridTrackSize::MinMax(Box::new((
                length(minimum as f32 / 64.),
                GridTrackSize::Fr(factor),
            )))
        })
        .collect();
    let (tree, root, _) = fixture(
        BoxStyle {
            size: [
                LengthValue::Px(available_units as f32 / 64.),
                LengthValue::Auto,
            ],
            ..source(columns, vec![length(10.)])
        },
        factors.len(),
    );
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let (id, _, _) = run(&mut job, root, 1);
    geometry(&job, id)
        .iter()
        .map(|(_, size)| size.width.raw())
        .collect()
}

#[test]
fn fractional_tracks_keep_the_carry_in_track_order() {
    for (space, expected) in [
        (5, [1, 2, 2]),
        (14, [4, 5, 4]),
        (65, [21, 22, 21]),
        (41600, [13866, 13867, 13867]),
    ] {
        assert_eq!(widths(space, &[0; 3], &[1.; 3]), expected, "{space} units");
    }
    assert_eq!(widths(65, &[0; 3], &[0.1, 2., 13.3]), [0, 8, 57]);
}

#[test]
fn a_frozen_minimum_spends_at_equality_and_keeps_the_carry_below_it() {
    assert_eq!(widths(20, &[0, 7, 0], &[1.; 3]), [6, 7, 6]);
    let factors = [4., 2., 4., 0.7, 3.];
    assert_eq!(
        widths(127, &[0, 19, 0, 0, 0], &factors),
        [36, 19, 37, 6, 28]
    );
    assert_eq!(
        widths(127, &[0, 20, 0, 0, 0], &factors),
        [36, 20, 37, 6, 27]
    );
}
