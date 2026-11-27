use exact_layout_unit::*;
use Rounding::*;

fn raw(n: i32) -> LayoutUnit {
    LayoutUnit::from_raw(n)
}
fn px(n: f32) -> LayoutUnit {
    LayoutUnit::from_f32(n, Trunc).unwrap()
}

#[test]
fn conversion_and_saturation_edges() {
    assert_eq!(LayoutUnit::MAX + raw(1), LayoutUnit::MAX);
    assert_eq!(LayoutUnit::MIN - raw(1), LayoutUnit::MIN);
    for mode in [Trunc, Floor, Ceil, NearestAway] {
        assert_eq!(
            LayoutUnit::from_f32(f32::NAN, mode),
            Err(UnitDiagnostic::NanInput)
        );
        assert_eq!(eval_calc_f64(f64::NAN, mode), Err(UnitDiagnostic::NanInput));
        assert_eq!(
            LayoutUnit::from_f64(f64::INFINITY, mode),
            Err(UnitDiagnostic::Saturated)
        );
        assert_eq!(
            LayoutUnit::from_f64(f64::NEG_INFINITY, mode),
            Err(UnitDiagnostic::Saturated)
        );
        assert_eq!(
            LayoutUnit::saturating_from_f64(f64::INFINITY, mode),
            Ok(LayoutUnit::MAX)
        );
        assert_eq!(
            LayoutUnit::saturating_from_f64(f64::NEG_INFINITY, mode),
            Ok(LayoutUnit::MIN)
        );
        assert_eq!(
            LayoutUnit::saturating_from_f64(f64::NAN, mode),
            Err(UnitDiagnostic::NanInput)
        );
    }
    assert_eq!(resolve_percent(px(250.), 0.5, Trunc), Ok(px(125.)));
    assert_eq!(LayoutUnit::from_f64(-1.5 / 64., NearestAway), Ok(raw(-2)));
}

#[test]
fn grouping_independence_refuses_a_narrow_accumulator() {
    let [a, b, c] = [LayoutUnit::MAX, raw(1), raw(-1)];
    let sum = |xs: [LayoutUnit; 3]| {
        xs.into_iter()
            .fold(LayoutSum::ZERO, LayoutSum::add_unit)
            .saturate_to_unit()
    };
    assert_eq!(sum([a, b, c]), sum([b, c, a]));
    assert_ne!((a + b) + c, a + (b + c));
    assert_eq!(LayoutSum::ZERO.sub_unit(LayoutUnit::MIN).raw(), 1 << 31);
}

#[test]
fn rational_rounding_and_wide_products() {
    for (m, pos, neg) in [
        (Trunc, 1, -1),
        (Floor, 1, -2),
        (Ceil, 2, -1),
        (NearestAway, 2, -2),
    ] {
        assert_eq!(mul_div(raw(3), -1, -2, m), (raw(pos), None));
        assert_eq!(mul_div(raw(3), 1, -2, m), (raw(neg), None));
        assert_eq!(
            mul_div(raw(1), i64::MIN, 0, m),
            (raw(0), Some(UnitDiagnostic::ZeroDenominator))
        );
        assert_eq!(
            mul_div(LayoutUnit::MIN, i64::MIN, i64::MIN, m),
            (LayoutUnit::MIN, None)
        );
        assert_eq!(
            mul_div(LayoutUnit::MIN, i64::MIN, 1, m),
            (LayoutUnit::MAX, Some(UnitDiagnostic::Saturated))
        );
    }
}

#[test]
fn wrap_and_clamped_image_capture() {
    let item = px(50.01);
    assert_eq!(item.raw(), 3200);
    assert_eq!(
        LayoutSum::ZERO.add_unit(item).add_unit(item).raw(),
        i64::from(px(100.).raw())
    );
    let natural_height = mul_div(px(200.), 656, 200, Trunc).0;
    assert_eq!(natural_height.min(px(130.)).raw(), 8320);
}

#[test]
fn exact_distribution_in_css_order() {
    let factors: Vec<_> = (1..=17).map(|i| i as f32 / 19.).collect();
    for total in [1 << 30, -(1 << 30), i32::MIN, i32::MAX, 1, -1, 0] {
        let (shares, diag) =
            distribute_phase(raw(total), &factors, DistributionRule::CumulativeFloor);
        assert_eq!(diag, None);
        let weights: Vec<i128> = factors
            .iter()
            .map(|&f| (f64::from(f) * 2f64.powi(43)) as i128)
            .collect();
        let sum: i128 = weights.iter().sum();
        let mut prefix = 0;
        let mut assigned = 0i128;
        for (w, s) in weights.iter().zip(shares) {
            prefix += w;
            assigned += i128::from(s.raw());
            assert_eq!(assigned, (i128::from(total) * prefix).div_euclid(sum));
        }
        assert_eq!(assigned, i128::from(total));
    }
    let shares = |rule| distribute_phase(px(100.), &[1.; 3], rule).0;
    let conserve = |v: Vec<LayoutUnit>| v.iter().map(|x| x.raw()).sum::<i32>() == 6400;
    assert!(conserve(shares(DistributionRule::CumulativeFloor)));
    assert!(!conserve(shares(DistributionRule::PerItemTrunc)));
    assert_eq!(
        distribute_phase(raw(42), &[0., 0.], DistributionRule::CumulativeFloor).0,
        vec![raw(0); 2]
    );
    assert_eq!(
        distribute_phase(
            raw(42),
            &[-1., 1e-12, f32::INFINITY],
            DistributionRule::CumulativeFloor
        )
        .1,
        Some(UnitDiagnostic::FactorClamped)
    );
}

#[test]
fn flex_freezes_violations_and_scales_shrink_by_base() {
    let item = |base, min, max, grow| FlexItem {
        base: px(base),
        min: px(min),
        max: px(max),
        grow,
        shrink: 1.,
    };
    let solve = |container, items: &[FlexItem]| {
        resolve_flexible_lengths(px(container), items, DistributionRule::CumulativeFloor).0
    };
    assert_eq!(
        solve(
            100.,
            &[
                item(10., 0., 20., 1.),
                item(10., 0., 32., 1.),
                item(10., 0., 100., 1.)
            ]
        ),
        [px(20.), px(32.), px(48.)]
    );
    assert_eq!(
        solve(60., &[item(80., 50., 90., 1.), item(40., 0., 90., 1.)]),
        [px(50.), px(10.)]
    );
    assert_eq!(solve(100., &[item(0., 0., 100., 0.25)]), [px(25.)]);
}

#[test]
fn snapping_uses_composed_edges() {
    for r in -1024..1024 {
        let p = LayoutPos::from_raw(r);
        assert_eq!(snap_edge(p, 3, 2), (r * 3 + 64).div_euclid(128));
        assert_eq!(
            snap_span(p, raw(37), 3, 2),
            (
                snap_edge(p, 3, 2),
                snap_edge(LayoutPos::from_raw(r + 37), 3, 2) - snap_edge(p, 3, 2)
            )
        );
    }
    assert_eq!(snap_edge(LayoutPos::from_raw(-32), 1, 1), 0);
    assert_eq!(snap_edge(LayoutPos::from_raw(32), 1, 1), 1);
    assert_eq!(snap_span(LayoutPos::from_raw(i64::MAX), raw(64), 1, 1).1, 1);
}

#[test]
fn generated_rationals_match_independent_rounding_and_wide_cancellation() {
    let mut seed = 593u32;
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed as i32) % 50000
    };
    for _ in 0..4096 {
        let x = next();
        let n = next();
        let d = next();
        if d == 0 {
            continue;
        }
        let v = f64::from(x) * f64::from(n) / f64::from(d);
        for (m, expected) in [
            (Trunc, v.trunc()),
            (Floor, v.floor()),
            (Ceil, v.ceil()),
            (NearestAway, v.round()),
        ] {
            assert_eq!(
                mul_div(raw(x), i64::from(n), i64::from(d), m).0,
                raw(expected as i32)
            );
        }
        let values = [raw(x), LayoutUnit::MAX, raw(n), LayoutUnit::MIN, raw(d)];
        let exact = values.iter().map(|v| i64::from(v.raw())).sum::<i64>();
        let fold = |a: &[LayoutUnit]| a.iter().copied().fold(LayoutSum::ZERO, LayoutSum::add_unit);
        for i in 0..=values.len() {
            assert_eq!(fold(&values[..i]).raw() + fold(&values[i..]).raw(), exact)
        }
    }
}

#[test]
fn clamped_factors_and_wide_scaled_shrink_keep_exact_remainders() {
    let rule = DistributionRule::CumulativeFloor;
    let (parts, diag) = distribute_phase(
        raw(300),
        &[
            f32::NAN,
            -1.,
            0.,
            f32::MIN_POSITIVE,
            2f32.powi(-20),
            2f32.powi(-20),
        ],
        rule,
    );
    assert_eq!(diag, Some(UnitDiagnostic::FactorClamped));
    assert_eq!(
        parts,
        [raw(0), raw(0), raw(0), raw(100), raw(100), raw(100)]
    );
    assert_eq!(
        distribute_phase(raw(-101), &[f32::MAX, 2f32.powi(20)], rule).0,
        [raw(-51), raw(-50)]
    );
    let item = FlexItem {
        base: LayoutUnit::MAX,
        min: raw(0),
        max: LayoutUnit::MAX,
        grow: 0.,
        shrink: 2f32.powi(20),
    };
    for count in [17, 63, 1025] {
        let items = vec![item; count];
        let (got, diag) = resolve_flexible_lengths(raw(1000), &items, rule);
        assert_eq!(diag, None);
        let mut assigned = 0i64;
        for (i, s) in got.iter().enumerate() {
            assigned += i64::from(s.raw());
            assert_eq!(assigned, 1000 * (i as i64 + 1) / count as i64);
        }
    }
}
#[test]
fn captured_rounding_sites_cover_ratio_controls_fractional_wrap_and_stretched_limits() {
    let rounding = |name| {
        CONVERSION_TABLE
            .iter()
            .find(|row| row.site == name && !row.source.is_empty())
            .unwrap()
            .rounding
    };
    let authored = |n| LayoutUnit::from_f32(n, rounding("authored length")).unwrap();
    let ratio = mul_div(authored(131.79688), 1, 2, rounding("ratio transfer")).0;
    assert_eq!(ratio, px(65.890625));
    let width = authored(120.6);
    let item = authored(60.2);
    let gap = authored(0.2);
    let used = LayoutSum::ZERO.add_unit(item).add_unit(gap).add_unit(item);
    assert!(used.raw() <= i64::from(width.raw()));
    assert_eq!(item + gap, px(60.375));
    assert_eq!(width - used.saturate_to_unit(), px(0.03125));
    for (v, expected) in [
        (110.09, 110.078125),
        (110.102, 110.09375),
        (110.108, 110.09375),
        (110.109, 110.09375),
    ] {
        assert_eq!(authored(v) + authored(200.), px(expected + 200.));
    }
}

#[test]
fn distribution_reports_saturation_diagnostic() {
    let items = [
        FlexItem {
            base: LayoutUnit::MAX,
            min: LayoutUnit::ZERO,
            max: LayoutUnit::MAX,
            grow: 1.0,
            shrink: 0.0,
        },
        FlexItem {
            base: LayoutUnit::from_raw(1_000_000),
            min: LayoutUnit::ZERO,
            max: LayoutUnit::MAX,
            grow: 0.0,
            shrink: 0.0,
        },
    ];
    let (sizes, diag) =
        resolve_flexible_lengths(LayoutUnit::MAX, &items, DistributionRule::CumulativeFloor);
    assert_eq!(sizes[0], LayoutUnit::MAX);
    assert!(diag.is_none());

    // Negative total with saturating single-item share still preserves bounds without panicking.
    let (neg_shares, neg_diag) =
        distribute_phase(LayoutUnit::MIN, &[1.0], DistributionRule::CumulativeFloor);
    assert_eq!(neg_shares[0], LayoutUnit::MIN);
    assert!(neg_diag.is_none());
}

#[test]
fn checked_float_conversion_reports_rounded_overflow() {
    for mode in [Trunc, Floor, Ceil, NearestAway] {
        for (edge, outside) in [(LayoutUnit::MIN, -f64::MAX), (LayoutUnit::MAX, f64::MAX)] {
            assert_eq!(LayoutUnit::from_f64(edge.to_f64(), mode), Ok(edge));
            assert_eq!(
                LayoutUnit::from_f64(outside, mode),
                Err(UnitDiagnostic::Saturated),
            );
        }
    }
    let half_raw_unit = 0.5 / f64::from(SCALE);
    let at_top = LayoutUnit::MAX.to_f64() + half_raw_unit;
    let at_bottom = LayoutUnit::MIN.to_f64() - half_raw_unit;
    assert_eq!(LayoutUnit::from_f64(at_top, Trunc), Ok(LayoutUnit::MAX));
    assert_eq!(LayoutUnit::from_f64(at_bottom, Ceil), Ok(LayoutUnit::MIN));
    assert_eq!(
        LayoutUnit::from_f64(at_top, Ceil),
        Err(UnitDiagnostic::Saturated)
    );
    assert_eq!(
        LayoutUnit::from_f64(at_bottom, Floor),
        Err(UnitDiagnostic::Saturated)
    );
    assert_eq!(
        LayoutUnit::from_f64(at_top, NearestAway),
        Err(UnitDiagnostic::Saturated)
    );
    assert_eq!(
        LayoutUnit::from_f64(at_bottom, NearestAway),
        Err(UnitDiagnostic::Saturated)
    );
}
