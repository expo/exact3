//! Read the style passed to the layout driver and the runner's computed row, including
//! values that happen to give the same frame in this particular parent.
use exact_core::style_ir::{ComputedStyle, StyleValue};
use exact_kernel::{Dimension, RowValue, StyleId as K};

fn dimension(v: StyleValue) -> RowValue<'static> {
    RowValue::Dimension(match v {
        StyleValue::Length(x) => Dimension::Points(x as f32 / 64.),
        StyleValue::Points(bits) => Dimension::Points(f32::from_bits(bits)),
        StyleValue::Percent(p) => Dimension::Percent(p as f32 / 100.),
        StyleValue::Calc(c) => Dimension::Calc(c.basis_points as f32 / 100., c.length as f32 / 64.),
        StyleValue::Math(id) => exact_core_link::math_dimension(id).expect("interned math"),
        StyleValue::Auto => Dimension::Auto,
        _ => panic!("not a dimension: {v:?}"),
    })
}

pub(super) fn row(k: K, s: &ComputedStyle) -> Option<RowValue<'static>> {
    use exact_core::style_ir::{Direction, Display};
    Some(match k {
        K::Display => RowValue::Enum(match s.display {
            Display::Block => "block",
            Display::Flex => "flex",
            Display::Grid => "grid",
            Display::None => "none",
        }),
        K::PositionType => {
            RowValue::Enum(["static", "relative", "absolute", "sticky"][s.position as usize])
        }
        K::Top | K::Right | K::Bottom | K::Left => dimension(
            s.insets[match k {
                K::Top => 0,
                K::Right => 1,
                K::Bottom => 2,
                _ => 3,
            }],
        ),
        K::Direction => RowValue::Enum(match s.direction {
            Direction::Ltr => "ltr",
            Direction::Rtl => "rtl",
        }),
        K::AlignSelf => RowValue::Enum(
            [
                "auto",
                "normal",
                "start",
                "end",
                "center",
                "flex-start",
                "flex-end",
                "stretch",
                "baseline",
            ][s.align_self as usize],
        ),
        K::OverflowX | K::OverflowY => RowValue::Enum(
            ["visible", "hidden", "scroll", "auto", "clip"]
                [s.overflow[usize::from(k == K::OverflowY)] as usize],
        ),
        K::TextColor if s.text.paired_ink() => {
            RowValue::ColorValue(exact_kernel::ColorValue::LightDark(
                exact_kernel::Color(s.color),
                exact_kernel::Color(s.dark),
            ))
        }
        K::TextColor if s.text.role_ink() => {
            RowValue::ColorValue(exact_kernel::ColorValue::Role((s.color - 1) as u8))
        }
        K::TextColor if s.text.colour() => RowValue::ColorValue(exact_kernel::ColorValue::Fixed(
            exact_kernel::Color(s.color),
        )),
        K::FontStyle => {
            RowValue::Enum(exact_kernel::FontStyle::from_wire(s.text.face.slant)?.name())
        }
        K::FontFamily => RowValue::Number(s.text.face.family.into()),
        K::FontVariantNumeric => RowValue::Number(s.text.face.numeric.into()),
        K::PointerEvents => RowValue::Enum(if s.interactive() == Some(false) {
            "none"
        } else {
            "auto"
        }),
        K::ScrollSnapType => {
            RowValue::Enum(exact_kernel::ScrollSnapType::from_wire(s.snap() & 0x0f)?.name())
        }
        K::ScrollSnapAlign => {
            RowValue::Enum(exact_kernel::ScrollSnapAlign::from_wire(s.snap() >> 4)?.name())
        }
        K::AspectRatio => {
            let (auto, ratio) = s.aspect_ratio();
            let value = Box::leak(Box::new(exact_kernel::ratio::AspectRatio { auto, ratio }));
            RowValue::AspectRatio(value)
        }
        K::LetterSpacing => RowValue::Number(f64::from(f32::from_bits(s.typography().spacing))),
        K::LineClamp => RowValue::Number(s.typography().clamp.into()),
        K::WhiteSpace => {
            RowValue::Enum(exact_kernel::WhiteSpace::from_wire(s.typography().whitespace)?.name())
        }
        K::TextOverflow => {
            RowValue::Enum(exact_kernel::TextOverflow::from_wire(s.typography().overflow)?.name())
        }
        K::TextDecorationLine => RowValue::Enum(
            exact_kernel::TextDecorationLine::from_wire(s.typography().decoration)?.name(),
        ),
        K::OverflowWrap => RowValue::Enum(
            exact_kernel::OverflowWrap::from_wire(s.typography().overflow_wrap)?.name(),
        ),
        K::Hyphens => RowValue::Enum(
            s.typography()
                .hyphens
                .checked_sub(1)
                .and_then(exact_kernel::Hyphens::from_wire)
                .unwrap_or_default()
                .name(),
        ),

        K::LineHeight => {
            use exact_core::style_ir::named::LeadingKind::*;
            let start = s.text.start;
            let n = f32::from_bits(start.leading);
            RowValue::LineHeight(match start.leading_kind {
                Number => exact_kernel::LineHeight::Number(n),
                Points => exact_kernel::LineHeight::Length(n),
                Fallback | Shorthand if start.leading != 0 => exact_kernel::LineHeight::Number(n),
                _ => exact_kernel::LineHeight::Normal,
            })
        }
        K::FontSize => RowValue::Number(f64::from(s.text.size(s.font_size))),
        K::FontWeight if s.text.weight != 0 => RowValue::Number(f64::from(s.text.weight)),
        K::TextAlign if s.text.alignment != 0 => RowValue::Enum(
            ["left", "center", "right", "justify", "start", "end"][s.text.alignment as usize - 1],
        ),
        key if key.name().starts_with("border_width_")
            || key.name().starts_with("border_style_") =>
        {
            let side = ["top", "right", "bottom", "left"]
                .iter()
                .position(|s| key.name().ends_with(s))?;
            if key.name().starts_with("border_width_") {
                RowValue::Number(f64::from(f32::from_bits(s.border_width[side])))
            } else {
                RowValue::Enum(
                    ["none", "hidden", "solid", "inset", "dotted", "dashed"]
                        [s.border_style[side] as usize],
                )
            }
        }
        K::Width => dimension(s.width),
        K::Height => dimension(s.height),
        K::MinWidth => dimension(s.limits[0][0]),
        K::MinHeight => dimension(s.limits[0][1]),
        K::MaxWidth => dimension(s.limits[1][0]),
        K::MaxHeight => dimension(s.limits[1][1]),
        K::PaddingTop => dimension(s.padding[0]),
        K::PaddingRight => dimension(s.padding[1]),
        K::PaddingBottom => dimension(s.padding[2]),
        K::PaddingLeft => dimension(s.padding[3]),
        K::MarginTop => dimension(s.margin[0]),
        K::MarginRight => dimension(s.margin[1]),
        K::MarginBottom => dimension(s.margin[2]),
        K::MarginLeft => dimension(s.margin[3]),
        K::RowGap | K::ColumnGap => match s.gap[usize::from(k == K::ColumnGap)] {
            StyleValue::Length(n) => RowValue::Number(f64::from(n) / 64.),
            StyleValue::Points(bits) => RowValue::Number(f32::from_bits(bits).into()),
            v => panic!("non-length gap {v:?}"),
        },
        K::FlexDirection => RowValue::Enum(match s.flex_direction {
            exact_core::style_ir::FlexDirection::Row => "row",
            exact_core::style_ir::FlexDirection::Column => "column",
        }),
        K::FlexWrap => RowValue::Enum(["nowrap", "wrap", "wrap-reverse"][usize::from(s.wrap)]),
        K::AlignContent | K::JustifyContent => {
            let code = if k == K::AlignContent {
                s.align_content
            } else {
                s.justify
            };
            RowValue::Enum(
                [
                    "normal",
                    "start",
                    "end",
                    "center",
                    "flex-start",
                    "flex-end",
                    "space-between",
                    "space-around",
                    "space-evenly",
                    "stretch",
                ][usize::from(code)],
            )
        }
        K::AlignItems => RowValue::Enum(match s.align {
            exact_core::style_ir::Align::Start => "start",
            exact_core::style_ir::Align::Center => "center",
            exact_core::style_ir::Align::End => "end",
            exact_core::style_ir::Align::Stretch => "stretch",
            exact_core::style_ir::Align::Baseline => "baseline",
            exact_core::style_ir::Align::FlexStart => "flex-start",
            exact_core::style_ir::Align::FlexEnd => "flex-end",
        }),
        K::FlexBasis => dimension(s.flex_basis),
        K::FlexGrow => RowValue::Number(s.grow().into()),
        K::FlexShrink => RowValue::Number(s.shrink().into()),
        K::BoxSizing => RowValue::Enum(if s.border_box {
            "border-box"
        } else {
            "content-box"
        }),
        K::Appearance => RowValue::Enum(match s.appearance {
            1 => "auto",
            2 => "none",
            _ => return None,
        }),
        _ => return None,
    })
}

pub(super) fn compare(attr: &str, src: &str, miss_edit: bool) -> Result<(), String> {
    let p = contract::compile(src).map_err(|e| format!("{e:?}"))?;
    let mut changing = p.bindings.iter().filter(|b| {
        b.kind == exact_plan::BindingKind::Style
            && super::style_literals::Literal::read(&p, b).is_none()
    });
    let field = changing
        .next()
        .and_then(|b| K::from_bit(u32::from(b.id)))
        .ok_or_else(|| format!("missing {attr}"))?;
    assert!(changing.next().is_none(), "the probe changes one field");
    let mut core =
        exact_core_link::boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web)?;
    let id = core.target("box").unwrap();
    let boot = row(field, &core.core().computed_style(id).unwrap());
    let mut runner = exact_runner::Runner::boot(
        p.clone(),
        (),
        exact_kernel::Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    let view = *runner.handlers().keys().next().unwrap();
    for step in [None, Some("0"), Some("1"), Some("0"), Some("0")] {
        if let Some(input) = step {
            core.action(exact_plan::ActionsId(0), &[exact_plan::Value::str(input)])
                .unwrap();
            runner
                .dispatch(view, exact_runner::Event::Input(input.into()))
                .unwrap();
        }
        let style = core
            .core()
            .computed_style(core.target("box").unwrap())
            .unwrap();
        let k = runner.kernel();
        let n = k
            .node_by_key(k.find_first_by_test_id("box").unwrap())
            .unwrap();
        let expected = n.style.get(field);
        let actual = if miss_edit {
            boot.clone()
        } else {
            row(field, &style)
        }
        .ok_or_else(|| format!("{attr}: missing solver input"))?;
        if actual != expected {
            return Err(format!(
                "{attr} after {step:?}: {actual:?} differs from {expected:?}"
            ));
        }
    }
    Ok(())
}
