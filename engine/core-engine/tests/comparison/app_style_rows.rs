//! Read the mounted row in each engine using the same plan declaration. A declaration
//! that never mounts or cannot be paired by its instance has no computed-row witness.
use super::*;
use exact_core_plan::paint::{self, PaintField};
use exact_kernel::{ColorValue, RowValue, StyleId};
use exact_plan::NodesId;

type Counts = BTreeMap<&'static str, [usize; 3]>;

pub(super) fn compare_row<'a>(
    field: StyleId,
    node: &exact_kernel::NodeRef<'_>,
    style: &exact_core::style_ir::ComputedStyle,
    paint: impl Fn([f32; 2]) -> Option<paint::PaintInputs<'a>>,
) -> Option<bool> {
    let expected = node.computed(field);
    if let Some(actual) = super::box_fields::row(field, style) {
        return Some(actual == expected);
    }
    let reader = paint::field(field.name())?;
    if reader == PaintField::ZIndex {
        return Some(paint([40., 20.]).and_then(|p| p.z_index) == node.style.z_index);
    }
    if reader == PaintField::Opacity {
        let opacity = paint([40., 20.]).and_then(|p| p.opacity).unwrap_or(1.);
        return Some(opacity == node.style.opacity.clamp(0., 1.));
    }
    if reader == PaintField::Shadows {
        let RowValue::BoxShadow(expected) = expected else {
            return Some(false);
        };
        let paint = paint([40., 20.]);
        let actual = paint.as_ref().map_or(&[][..], |p| p.shadows);
        return Some(
            actual.len() == expected.shadows().len()
                && actual.iter().zip(expected.shadows()).all(|(a, s)| {
                    let colour = match s.color {
                        ColorValue::Fixed(c) => paint::ShadowColour::Fixed(c.0),
                        ColorValue::LightDark(l, d) => paint::ShadowColour::Pair([l.0, d.0]),
                        _ => return false,
                    };
                    a.colour == colour
                        && a.inset == s.inset
                        && a.geometry
                            == [s.offset.x, s.offset.y, s.blur, s.spread].map(f32::to_bits)
                }),
        );
    }
    if reader == PaintField::Tint {
        use paint::Tint;
        let present = node.style.mask.has(field);
        let expected = match node.style.tint_color {
            Some(ColorValue::Fixed(c)) => Tint::Pair([c.0; 2]),
            Some(ColorValue::LightDark(l, d)) => Tint::Pair([l.0, d.0]),
            Some(ColorValue::Role(id)) => Tint::Role(id + 1),
            Some(_) => return None,
            None => Tint::Current,
        };
        return Some(paint([40., 20.]).and_then(|p| p.tint) == present.then_some(expected));
    }
    if reader == PaintField::ObjectFit {
        return Some(
            paint([40., 20.]).and_then(|p| p.object_fit.checked_sub(1))
                == Some(node.style.object_fit as u32),
        );
    }
    if reader == PaintField::Translate {
        return Some(
            paint([40., 20.]).and_then(|p| p.translate)
                == node
                    .style
                    .mask
                    .has(field)
                    .then_some([node.style.translate.x, node.style.translate.y]),
        );
    }
    if reader == PaintField::TranslatePercent {
        return Some(
            paint([40., 20.]).and_then(|p| p.translate_percent)
                == node.style.mask.has(field).then_some([
                    node.style.translate_percent.x,
                    node.style.translate_percent.y,
                ]),
        );
    }
    if reader == PaintField::TranslateZ {
        return Some(
            paint([40., 20.]).and_then(|p| p.translate_z)
                == node.style.mask.has(field).then_some(node.style.translate_z),
        );
    }
    if reader == PaintField::Scale {
        return Some(
            paint([40., 20.]).and_then(|p| p.scale)
                == node.style.mask.has(field).then_some(node.style.scale),
        );
    }
    if reader == PaintField::ColorScheme {
        return Some(
            paint([40., 20.]).and_then(|p| p.color_scheme)
                == node
                    .style
                    .mask
                    .has(field)
                    .then_some(node.style.color_scheme as u8),
        );
    }
    if reader == PaintField::AccentColor {
        use paint::AccentColor;
        let present = node.style.mask.has(field);
        let expected = match node.style.accent_color {
            None => AccentColor::Auto,
            Some(ColorValue::Role(id)) if exact_kernel::style::roles::is_tint_role(id) => {
                AccentColor::Inherit
            }
            Some(colour) => match colour.fallback() {
                ColorValue::Fixed(c) => AccentColor::Pair([c.0; 2]),
                ColorValue::LightDark(l, d) => AccentColor::Pair([l.0, d.0]),
                _ => return None,
            },
        };
        return Some(paint([40., 20.]).and_then(|p| p.accent_color) == present.then_some(expected));
    }
    if matches!(reader, PaintField::Fill | PaintField::Stroke) {
        use exact_kernel::svg::Paint as SvgPaint;
        use paint::VectorColor;
        let RowValue::Paint(svg) = expected else {
            return Some(false);
        };
        let want = match svg {
            SvgPaint::None => VectorColor::None,
            SvgPaint::CurrentColor => VectorColor::Current,
            SvgPaint::Color(ColorValue::Fixed(c)) => VectorColor::Pair([c.0; 2]),
            SvgPaint::Color(ColorValue::LightDark(l, d)) => VectorColor::Pair([l.0, d.0]),
            SvgPaint::Color(ColorValue::Role(id)) => VectorColor::Role(*id + 1),
            _ => return None,
        };
        let got = paint([40., 20.]).and_then(|p| {
            if reader == PaintField::Fill {
                p.fill
            } else {
                p.stroke
            }
        });
        return Some(got == Some(want));
    }
    if let PaintField::Corner(i) = reader {
        let RowValue::Dimension(d) = expected else {
            return Some(false);
        };
        for size in [[40., 90.], [100., 20.]] {
            let Some(inputs) = paint(size) else {
                return Some(false);
            };
            let got = inputs.corners[i];
            let expected = size.map(|basis| d.at_basis(&Default::default(), basis).max(0.));
            if got != expected {
                return Some(false);
            }
        }
        return Some(true);
    }
    if let (PaintField::Border(i), RowValue::Enum("currentcolor")) = (reader, &expected) {
        return Some(
            paint([40., 20.]).is_some_and(|p| p.borders[i].is_none() && p.roles[i + 1] == 0),
        );
    }
    let RowValue::ColorValue(c) = expected else {
        return None;
    };
    if let ColorValue::Role(role) = c {
        let slot = match reader {
            PaintField::Background => 0,
            PaintField::Border(i) => i + 1,
            _ => return None,
        };
        return Some(paint([40., 20.]).is_some_and(|p| p.roles[slot] == role + 1));
    }
    let pair = match c {
        ColorValue::Fixed(c) => [c.0; 2],
        ColorValue::LightDark(l, d) => [l.0, d.0],
        _ => return None,
    };
    let Some(inputs) = paint([40., 20.]) else {
        return Some(false);
    };
    Some(match reader {
        PaintField::Background => pair == inputs.background,
        PaintField::Border(i) => Some(pair) == inputs.borders[i],
        _ => unreachable!(),
    })
}

struct PendingSources;
impl exact_runner::DataSource for PendingSources {
    fn query(
        &mut self,
        source: &str,
        _: &[exact_plan::Value],
    ) -> Result<exact_plan::Value, exact_runner::DataError> {
        Err(exact_runner::DataError::UnknownSource(source.into()))
    }
    fn ready(&self) -> bool {
        false
    }
}

pub(super) fn observe(
    p: &Plan,
    counts: &mut Counts,
) -> Result<BTreeMap<StyleId, Vec<exact_plan::BindingsId>>, String> {
    let mut paired = BTreeMap::<_, Vec<_>>::new();
    let core = exact_core_link::boot(p, 1, Default::default(), exact_core_plan::StyleColumn::Web)?;
    let runner = exact_runner::Runner::boot(
        p.clone(),
        PendingSources,
        exact_kernel::Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .map_err(|e| format!("{e:?}"))?;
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
    let mut reference = BTreeMap::<NodesId, Vec<_>>::new();
    for (view, decl, _) in runner.sites_all() {
        reference.entry(decl).or_default().push(view);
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
        // Multiple copies of a declaration need their instance keys paired. Until
        // the core reader exposes them, none is claimed to be its counterpart.
        let pairs = mounted
            .get(&decl)
            .zip(reference.get(&decl))
            .and_then(|(a, b)| {
                if let ([row], [view]) = (&a[..], &b[..]) {
                    Some((row, runner.kernel().node(*view)?))
                } else {
                    None
                }
            });
        for k in ks {
            let result = pairs.as_ref().and_then(|(row, node)| {
                let style = core.core().computed_style(row.id)?;
                compare_row(k, node, &style, |size| {
                    core.style_reader().paint(decl.0, row, size)
                })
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
    let runner = exact_runner::Runner::boot(
        oracle.clone(),
        (),
        exact_kernel::Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .ok()?;
    let k = runner.kernel();
    let reference = k.node_by_key(k.find_first_by_test_id("sample")?)?;
    let style = session.core().computed_style(id)?;
    compare_row(field, &reference, &style, |size| {
        session.style_reader().paint(decl, &row, size)
    })
}

pub(super) const fn rule(parse: exact_core_plan::StyleLink) -> exact_core_plan::StyleUnit {
    exact_core_plan::StyleUnit {
        borders: Some(exact_core_plan::read_border),
        grid: None,
        typography: None,
        insets: None,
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
        links.in_column(exact_kernel::style::metrics::column()),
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
    let mut runner = exact_runner::Runner::boot(
        reference.clone(),
        (),
        exact_kernel::Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    let view = *runner.handlers().keys().next().unwrap();
    let order = exact_core_plan::mount_order(reference, links.regions);
    for step in 0..3 {
        if step != 0 {
            let message = if step == 1 { "0" } else { "1" };
            let (arguments, event) = if input {
                (
                    vec![exact_plan::Value::str(message)],
                    exact_runner::Event::Input(message.into()),
                )
            } else {
                (Vec::new(), exact_runner::Event::Press)
            };
            core.action(exact_plan::ActionsId(0), &arguments).unwrap();
            runner.dispatch(view, event).unwrap();
        }
        for name in targets {
            let id = core.target(name).unwrap();
            let rows = core.reader();
            let row = (0..rows.len())
                .filter_map(|i| rows.node_at(i))
                .find(|r| r.id == id)
                .unwrap();
            let decl = order[id.slot as usize];
            let k = runner.kernel();
            let node = k
                .node_by_key(k.find_first_by_test_id(name).unwrap())
                .unwrap();
            if compare_row(
                field,
                &node,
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
    let runner = exact_runner::Runner::boot(
        p.clone(),
        (),
        exact_kernel::Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    let kernel = runner.kernel();
    let node = kernel
        .node_by_key(kernel.find_first_by_test_id("sample").unwrap())
        .unwrap();
    for field in [
        StyleId::ObjectFit,
        StyleId::BorderColorRight,
        StyleId::BackgroundColor,
        StyleId::BorderRadiusTopLeft,
    ] {
        assert_eq!(sample(&p, &p, field), Some(true), "{field:?}");
        for empty in [false, true] {
            assert_eq!(
                compare_row(field, &node, &Default::default(), |_| empty
                    .then(Default::default)),
                Some(false),
                "{field:?}"
            );
        }
    }
}
