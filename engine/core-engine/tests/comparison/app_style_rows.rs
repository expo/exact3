//! Read the mounted row in each engine using the same plan declaration. A declaration
//! that never mounts or cannot be paired by its instance has no computed-row witness.
use super::*;
use exact_core_plan::paint::{self, PaintField};
use exact_plan::NodesId;
use exact_style_api::StyleId;

type Counts = BTreeMap<&'static str, [usize; 3]>;

fn paint_equal<'a, 'b>(
    reader: PaintField,
    expected: impl Fn([f32; 2]) -> Option<paint::PaintInputs<'b>>,
    actual: impl Fn([f32; 2]) -> Option<paint::PaintInputs<'a>>,
) -> Option<bool> {
    if reader == PaintField::Shadows {
        let e = expected([40., 20.]);
        let a = actual([40., 20.]);
        return Some(e.as_ref().map(|p| p.shadows) == a.as_ref().map(|p| p.shadows));
    }
    if reader == PaintField::Tint {
        return Some(
            expected([40., 20.]).and_then(|p| p.tint) == actual([40., 20.]).and_then(|p| p.tint),
        );
    }
    if reader == PaintField::ObjectFit {
        return Some(
            expected([40., 20.]).map(|p| p.object_fit) == actual([40., 20.]).map(|p| p.object_fit),
        );
    }
    if let PaintField::Corner(i) = reader {
        for size in [[40., 90.], [100., 20.]] {
            let (Some(e), Some(a)) = (expected(size), actual(size)) else {
                return Some(false);
            };
            if e.corners[i] != a.corners[i] {
                return Some(false);
            }
        }
        return Some(true);
    }
    let (Some(e), Some(a)) = (expected([40., 20.]), actual([40., 20.])) else {
        return Some(false);
    };
    Some(match reader {
        PaintField::Background => e.background == a.background && e.roles[0] == a.roles[0],
        PaintField::Border(i) => e.borders[i] == a.borders[i] && e.roles[i + 1] == a.roles[i + 1],
        _ => return None,
    })
}

pub(super) fn compare_row<'a, 'b>(
    field: StyleId,
    expected_style: &exact_core::style_ir::ComputedStyle,
    expected_paint: impl Fn([f32; 2]) -> Option<paint::PaintInputs<'b>>,
    style: &exact_core::style_ir::ComputedStyle,
    paint: impl Fn([f32; 2]) -> Option<paint::PaintInputs<'a>>,
) -> Option<bool> {
    if let (Some(expected), Some(actual)) = (
        super::box_fields::row(field, expected_style),
        super::box_fields::row(field, style),
    ) {
        return Some(actual == expected);
    }
    let reader = paint::field(field.name())?;
    paint_equal(reader, expected_paint, paint)
}

pub(super) fn observe(
    p: &Plan,
    counts: &mut Counts,
) -> Result<BTreeMap<StyleId, Vec<exact_plan::BindingsId>>, String> {
    let mut paired = BTreeMap::<_, Vec<_>>::new();
    let core = exact_core_link::boot(p, 1, Default::default(), exact_core_plan::StyleColumn::Web)?;
    let reference =
        exact_core_link::boot(p, 2, Default::default(), exact_core_plan::StyleColumn::Web)?;
    let order = exact_core_plan::mount_order(p, exact_core_link::DYNAMIC.regions);
    let reader = core.reader();
    let mut mounted = BTreeMap::<NodesId, Vec<_>>::new();
    for i in 0..reader.len() {
        let row = reader.node_at(i).ok_or("missing mounted row")?;
        let decl = order
            .get(row.id.slot as usize)
            .copied()
            .or_else(|| core.core().declaration(row.id).map(NodesId))
            .ok_or("missing node declaration")?;
        mounted.entry(decl).or_default().push(row);
    }
    let ref_reader = reference.reader();
    let mut ref_mounted = BTreeMap::<NodesId, Vec<_>>::new();
    for i in 0..ref_reader.len() {
        let row = ref_reader.node_at(i).ok_or("missing mounted row")?;
        let decl = order
            .get(row.id.slot as usize)
            .copied()
            .or_else(|| reference.core().declaration(row.id).map(NodesId))
            .ok_or("missing node declaration")?;
        ref_mounted.entry(decl).or_default().push(row);
    }
    for (i, n) in p.nodes.iter().enumerate() {
        let decl = NodesId(i as u32);
        let ks = n
            .bindings
            .iter()
            .map(|b| p.binding(b))
            .filter(|b| b.kind == BindingKind::Style)
            .map(|b| StyleId::from_bit(u32::from(b.id)).unwrap())
            .collect::<BTreeSet<_>>();
        if ks.is_empty() {
            continue;
        }
        let pairs = mounted
            .get(&decl)
            .zip(ref_mounted.get(&decl))
            .and_then(|(a, b)| {
                if let ([row], [ref_row]) = (&a[..], &b[..]) {
                    Some((row, ref_row))
                } else {
                    None
                }
            });
        for k in ks {
            let result = pairs.as_ref().and_then(|(row, ref_row)| {
                let style = core.core().computed_style(row.id)?;
                let ref_style = reference.core().computed_style(ref_row.id)?;
                compare_row(
                    k,
                    &ref_style,
                    |size| reference.style_reader().paint(decl.0, ref_row, size),
                    &style,
                    |size| core.style_reader().paint(decl.0, row, size),
                )
            });
            if result.is_some() {
                paired
                    .entry(k)
                    .or_default()
                    .extend(n.bindings.iter().filter(|&id| {
                        let b = p.binding(id);
                        b.kind == BindingKind::Style && b.id == k as u16
                    }));
            }
            let class = match result {
                Some(true) => 0,
                Some(false) => 1,
                None => 2,
            };
            counts.entry(k.name()).or_default()[class] += 1;
        }
    }
    Ok(paired)
}

/// A projected literal has one known test-id in each engine. Its typed result
/// still counts when two different values would draw the same empty box.
pub(super) fn sample(p: &Plan, oracle: &Plan, field: StyleId) -> Option<bool> {
    let session =
        exact_core_link::boot(p, 7, Default::default(), exact_core_plan::StyleColumn::Web).ok()?;
    let id = session.target("sample")?;
    let order = exact_core_plan::mount_order(p, exact_core_link::DYNAMIC.regions);
    let decl = order.get(id.slot as usize)?.0;
    let rows = session.reader();
    let row = (0..rows.len())
        .filter_map(|i| rows.node_at(i))
        .find(|r| r.id == id)?;
    let reference = exact_core_link::boot(
        oracle,
        8,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .ok()?;
    let ref_id = reference.target("sample")?;
    let ref_order = exact_core_plan::mount_order(oracle, exact_core_link::DYNAMIC.regions);
    let ref_decl = ref_order.get(ref_id.slot as usize)?.0;
    let ref_rows = reference.reader();
    let ref_row = (0..ref_rows.len())
        .filter_map(|i| ref_rows.node_at(i))
        .find(|r| r.id == ref_id)?;
    let style = session.core().computed_style(id)?;
    let ref_style = reference.core().computed_style(ref_id)?;
    compare_row(
        field,
        &ref_style,
        |size| reference.style_reader().paint(ref_decl, &ref_row, size),
        &style,
        |size| session.style_reader().paint(decl, &row, size),
    )
}

pub(super) const fn rule(parse: exact_core_plan::StyleLink) -> exact_core_plan::StyleUnit {
    exact_core_plan::StyleUnit {
        borders: Some(exact_core_plan::read_border),
        parse,
        ..*exact_core_link::DYNAMIC.styles.unwrap()
    }
}
pub(super) fn links(styles: &'static exact_core_plan::StyleUnit) -> exact_core_plan::Links {
    exact_core_plan::Links {
        styles: Some(styles),
        ..exact_core_link::DYNAMIC
    }
}

pub(super) fn boot(p: &Plan, links: exact_core_plan::Links) -> exact_core_plan::Session {
    exact_core_plan::boot_selected(
        p,
        7,
        Default::default(),
        "/",
        0.,
        links.in_column(exact_style_api::css::metrics::column()),
    )
    .unwrap()
}

/// Compare the selected rule against the same document, including real edits.
pub(super) fn edits_agree(
    reference: &Plan,
    links: exact_core_plan::Links,
    targets: &[&str],
    field: StyleId,
    input: bool,
) -> bool {
    let mut core = boot(reference, links);
    let mut ref_session = boot(reference, exact_core_link::DYNAMIC);
    let order = exact_core_plan::mount_order(reference, links.regions);
    let ref_order = exact_core_plan::mount_order(reference, exact_core_link::DYNAMIC.regions);
    for step in 0..3 {
        if step != 0 {
            let message = if step == 1 { "0" } else { "1" };
            let arguments = if input {
                vec![exact_plan::Value::str(message)]
            } else {
                Vec::new()
            };
            core.action(exact_plan::ActionsId(0), &arguments).unwrap();
            ref_session
                .action(exact_plan::ActionsId(0), &arguments)
                .unwrap();
        }
        for name in targets {
            let id = core.target(name).unwrap();
            let rows = core.reader();
            let row = (0..rows.len())
                .filter_map(|i| rows.node_at(i))
                .find(|r| r.id == id)
                .unwrap();
            let decl = order[id.slot as usize];
            let ref_id = ref_session.target(name).unwrap();
            let ref_rows = ref_session.reader();
            let ref_row = (0..ref_rows.len())
                .filter_map(|i| ref_rows.node_at(i))
                .find(|r| r.id == ref_id)
                .unwrap();
            let ref_decl = ref_order[ref_id.slot as usize];
            if compare_row(
                field,
                &ref_session.core().computed_style(ref_id).unwrap(),
                |size| ref_session.style_reader().paint(ref_decl.0, &ref_row, size),
                &core.core().computed_style(id).unwrap(),
                |size| core.style_reader().paint(decl.0, &row, size),
            ) != Some(true)
            {
                return false;
            }
        }
    }
    true
}

#[test]
fn a_missing_declared_paint_value_is_a_difference() {
    let p = contract::compile("component App\n  view\n    view object-fit=\"contain\" border-right-color=\"#123456\" background-color=\"#315273\" border-top-left-radius=4 testId=\"sample\"\n").unwrap();
    let session =
        exact_core_link::boot(&p, 7, Default::default(), exact_core_plan::StyleColumn::Web)
            .unwrap();
    let id = session.target("sample").unwrap();
    let order = exact_core_plan::mount_order(&p, exact_core_link::DYNAMIC.regions);
    let decl = order[id.slot as usize].0;
    let rows = session.reader();
    let row = (0..rows.len())
        .filter_map(|i| rows.node_at(i))
        .find(|r| r.id == id)
        .unwrap();
    let ref_style = session.core().computed_style(id).unwrap();
    for field in [
        StyleId::ObjectFit,
        StyleId::BorderColorRight,
        StyleId::BackgroundColor,
        StyleId::BorderRadiusTopLeft,
    ] {
        assert_eq!(sample(&p, &p, field), Some(true), "{field:?}");
        for empty in [false, true] {
            assert_eq!(
                compare_row(
                    field,
                    &ref_style,
                    |size| session.style_reader().paint(decl, &row, size),
                    &Default::default(),
                    |_| empty.then(Default::default),
                ),
                Some(false),
                "{field:?}"
            );
        }
    }
}
