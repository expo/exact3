//! Known limits of the font size's range (LLP 1190): each test holds today's outcome of
//! one case, so that a repair turns it over. The awaited rows
//! `layout.difference.font-range` and `cost.named-roots` name them.
use super::*;

/// The range's end in sixty-fourths: 3,355,443 points.
const END_UNITS: i32 = 214_748_352;
const RANGE: &str = "Refused(Fault(LayoutRefused(FontRange)))";

fn session() -> CoreSession {
    let mut inputs = SessionInputs::from(1);
    inputs.driver = Some(exact_core_layout::driver_all_without_inline);
    inputs.session()
}

fn styled(rules: &[(StylePropId, StyleValue)]) -> StyleSite {
    let rules: Vec<_> = rules.iter().map(|&(p, v)| property(p, v)).collect();
    StyleSite::new(StyleIr::compile(&rules).unwrap())
}

/// The range's end is the largest size whose tenfold is a coordinate, and a wrapped
/// field sample is taller than that: in a box one point wide a character of a million
/// points is wider than the offer, so the measurer stacks the sample's twenty
/// characters, and a text area's forty. The field is 20,000,000 points tall, inside the
/// coordinates. The text area's 40,000,000 are past them: a size inside the range is
/// refused, as a measured leaf.
#[test]
fn known_limit_a_text_area_of_a_million_points_is_refused_as_a_measured_leaf() {
    let space = Constraints::new(320 * 64, 640 * 64);
    let none = Constraints::default();
    let million = [
        (StylePropId::FONT_SIZE, StyleValue::Length(1_000_000 * 64)),
        (StylePropId::WIDTH, StyleValue::Length(64)),
    ];
    assert!(1_000_000 * 64 < END_UNITS);
    let mount = |kind| {
        let mut s = session();
        let root = s
            .turn(|t| t.layout_node("", None, LayoutKind::Container, space, StyleSite::default()))
            .unwrap();
        let mounted = s.turn(|t| t.layout_node("", Some(root), kind, none, styled(&million)));
        mounted
            .map(|id| observed(&s, id).rect.height / 64)
            .map_err(|verdict| format!("{verdict:?}"))
    };
    assert_eq!(mount(LayoutKind::Field), Ok(20_000_000));
    assert_eq!(LayoutRefusalKey::Leaf.key(), "layout.measured-leaf");
    assert_eq!(
        mount(LayoutKind::TextArea),
        Err("Refused(Fault(LayoutRefused(Leaf)))".into())
    );
}

/// A percentage and a `calc` read the size above in sixty-fourths, to the nearest. A box
/// of 1/2048 `em` under the 16-point body is 1/128 point, which the sixty-fourths hold
/// as one. A `calc` of two of that size and the range's end less a sixty-fourth is the
/// end exactly; read from the rounded size it is a sixty-fourth past it, and refused.
#[test]
fn known_limit_a_calc_that_is_the_ranges_end_is_refused_through_its_rounded_parent() {
    let space = Constraints::new(320 * 64, 640 * 64);
    let none = Constraints::default();
    let (kind, text) = (LayoutKind::Container, LayoutKind::Text);
    let mut s = session();
    let small = [(
        StylePropId::FONT_SIZE,
        StyleValue::Factor((1f32 / 2048.).to_bits()),
    )];
    let above = s
        .turn(|t| {
            let root = t.layout_node("", None, kind, space, StyleSite::default())?;
            t.layout_node("", Some(root), kind, none, styled(&small))
        })
        .unwrap();
    let style = s.computed_style(above).unwrap();
    assert_eq!(style.text.size(style.font_size), 1. / 128.);
    assert_eq!(style.font_size, 1);
    drop(style);
    let calc = |length| {
        let expr = CalcExpr {
            length,
            basis_points: 20_000,
        };
        [(StylePropId::FONT_SIZE, StyleValue::Calc(expr))]
    };
    // Exactly the end: two of 1/128 point and the end less 1/64.
    let exact = f64::from(END_UNITS - 1) / 64. + 2. / 128.;
    assert_eq!(exact, f64::from(END_UNITS) / 64.);
    let at_end =
        s.turn(|t| t.layout_node("x", Some(above), text, none, styled(&calc(END_UNITS - 1))));
    assert_eq!(format!("{at_end:?}"), format!("Err({RANGE})"));
    // A sixty-fourth less is the end by the rounded size, and commits there.
    let under = s
        .turn(|t| t.layout_node("x", Some(above), text, none, styled(&calc(END_UNITS - 2))))
        .unwrap();
    assert_eq!(s.computed_style(under).unwrap().font_size, END_UNITS);
}

/// An `em` length is asked the coordinates by its size, without its sign. The least
/// coordinate is one further from zero than the greatest: -2,097,152 `em` at 16 points
/// are -33,554,432 points, which the sixty-fourths hold, and the length is refused as
/// the positive one is. The multiple before it commits.
#[test]
fn known_limit_a_signed_em_length_at_the_least_coordinate_is_refused() {
    let space = Constraints::new(320 * 64, 640 * 64);
    let none = Constraints::default();
    let kind = LayoutKind::Container;
    let margin = |multiple: f32| {
        let mut s = session();
        let root = s
            .turn(|t| t.layout_node("", None, kind, space, StyleSite::default()))
            .unwrap();
        let left = [(StylePropId::MARGIN_LEFT, StyleValue::Em(multiple.to_bits()))];
        let mounted = s.turn(|t| t.layout_node("", Some(root), kind, none, styled(&left)));
        mounted
            .map(|id| observed(&s, id).rect.x)
            .map_err(|verdict| format!("{verdict:?}"))
    };
    assert_eq!(f64::from(-2_097_152f32 * 16.) * 64., f64::from(i32::MIN));
    assert_eq!(margin(-2_097_152.), Err(RANGE.into()));
    assert_eq!(margin(2_097_152.), Err(RANGE.into()));
    assert_eq!(margin(-2_097_151.875), Ok(i32::MIN + 128));
}

/// A change of body finds the named boxes by the pages of their set and masks out roots
/// already restyled per page via a page bitmask (`named_root_checks`), so among 1,024
/// named roots it performs 16 page-level root checks instead of a quadratic scan.
#[cfg(debug_assertions)]
#[test]
fn named_roots_are_skipped_by_page_mask_in_counted_constant_work_per_page() {
    const ROOTS: u64 = 1_024;
    let space = Constraints::new(320 * 64, 640 * 64);
    let named = [(StylePropId::FONT_SIZE, StyleValue::NamedFont(0))];
    let mut s = session();
    let roots = s
        .turn(|t| {
            let root = |_| t.layout_node("", None, LayoutKind::Container, space, styled(&named));
            (0..ROOTS).map(root).collect::<Result<Vec<_>, _>>()
        })
        .unwrap();
    assert!(roots.iter().zip(0..).all(|(root, slot)| root.slot == slot));
    s.resize_session(&roots, space, BodyFont::from_points(20.).unwrap())
        .unwrap();
    let counted = s.layout_counters();
    assert_eq!(
        (
            counted.restyle_visits,
            counted.named_reads,
            counted.named_root_checks,
        ),
        (ROOTS, ROOTS / 64, ROOTS / 64)
    );
}
