//! The current engine's style parser, answering for one declaration. A generated
//! product never links it: the generator bakes its answers into the product's style
//! link, and only the dynamic loader calls it at run time.
use super::{Declaration, Direction, StyleValue};
use exact_plan::{BindingsRow, Plan, Value};

#[path = "box_values.rs"]
mod box_values;
#[path = "paint_values.rs"]
mod paint_values;

/// Parse represented fields with the same row setter as the current engine.
/// A valid row with additional context or precision stays outside the admission domain.
pub fn parse(plan: &Plan, binding: &BindingsRow, value: &Value) -> Option<Declaration> {
    use exact_kernel::{style::relative::Unit, ColorValue, RowValue, StyleId as K, StyleProps};
    let id = K::from_bit(u32::from(binding.id))?;
    if id == K::BoxShadow {
        use super::paint::{ShadowColour, ShadowLayer, ShadowList};
        let mut patch = StyleProps::default();
        exact_runner::bridge::set_binding_style(&mut patch, binding, value, plan).ok()?;
        if !patch.mask.has(id) {
            return None;
        }
        let layers = patch.box_shadow.shadows();
        if layers.is_empty() {
            return Some(Declaration::EmptyShadow);
        }
        let layers = layers
            .iter()
            .map(|s| {
                Some(ShadowLayer {
                    colour: match s.color {
                        ColorValue::Fixed(c) => ShadowColour::Fixed(c.0),
                        ColorValue::LightDark(l, d) => ShadowColour::Pair([l.0, d.0]),
                        _ => return None,
                    },
                    geometry: [s.offset.x, s.offset.y, s.blur, s.spread].map(f32::to_bits),
                    inset: s.inset,
                })
            })
            .collect::<Option<Box<[_]>>>()?;
        return Some(Declaration::Shadows(ShadowList::new(layers)));
    }
    if let Some(field) = super::paint::field(id.name()) {
        return paint_values::parse(plan, binding, id, field, value).map(Declaration::Paint);
    }
    let box_property = super::style_operand(id).filter(|&p| box_values::supports(p));
    if box_property.is_none()
        && !matches!(
            id,
            K::TextColor
                | K::FontSize
                | K::LineHeight
                | K::FontStyle
                | K::FontFamily
                | K::FontVariantNumeric
                | K::FontWeight
                | K::TextAlign
                | K::Direction
                | K::PlaceholderColor
        )
    {
        return None;
    }
    let resolved;
    let value = if id == K::TextColor {
        if let Some(ink) = value
            .as_str()
            .and_then(|name| (super::THEME.colour)(plan, name))
        {
            resolved = Value::str(ink);
            &resolved
        } else {
            value
        }
    } else {
        value
    };
    if let Some(text) = value.as_str() {
        // Contextual lookups require a selected theme or a host colour receipt.
        if text.to_ascii_lowercase().contains("color(--")
            || text.contains("-exact-platform-color(")
            || box_property.is_some() && text.to_ascii_lowercase().contains("-exact-")
            || (exact_kernel::style::theme::names(text.trim())
                && exact_kernel::style::roles::role(text).is_none())
        {
            return None;
        }
    }
    if exact_runner::bridge::unsets(binding.id, value) {
        return (id != K::PlaceholderColor).then_some(Declaration::Clear);
    }
    let mut patch = StyleProps::default();
    if exact_runner::bridge::set_binding_style(&mut patch, binding, value, plan).is_err() {
        if id == K::PlaceholderColor {
            return None;
        }
        let mut shown = String::new();
        exact_runner::agent::untyped_json(value, &mut shown);
        return Some(Declaration::Invalid(format!(
            "invalid {} value {shown}; unset",
            id.name().replace('_', "-")
        )));
    }
    if !patch.mask.has(id) {
        return None;
    }
    if id == K::PlaceholderColor {
        return match patch.get(id) {
            RowValue::ColorValue(ColorValue::Fixed(c)) => {
                Some(Declaration::PlaceholderColour([c.0, c.0]))
            }
            RowValue::ColorValue(ColorValue::LightDark(l, d)) => {
                Some(Declaration::PlaceholderColour([l.0, d.0]))
            }
            _ => None,
        };
    }
    if let Some(p) = box_property {
        return box_values::lower(p, id, &patch, value).map(Declaration::Set);
    }
    let typed = match id {
        K::TextColor => match patch.text_color {
            ColorValue::Fixed(c) => StyleValue::Color(c.0),
            ColorValue::LightDark(l, d) => StyleValue::ColorPair([l.0, d.0]),
            ColorValue::Role(id) if cfg!(not(target_os = "ios")) => StyleValue::ColorRole(id + 1),
            _ => return None,
        },
        K::FontStyle => StyleValue::Keyword(patch.font_style as u16),
        K::FontFamily => StyleValue::Keyword(patch.font_family),
        K::FontVariantNumeric => StyleValue::Keyword(patch.font_variant_numeric.into()),
        K::LineHeight => match patch.line_height {
            exact_kernel::LineHeight::Normal => StyleValue::Auto,
            exact_kernel::LineHeight::Number(n) if n.is_finite() && n >= 0. => {
                StyleValue::Factor(n.to_bits())
            }
            exact_kernel::LineHeight::Length(n) => {
                let units = f64::from(n) * 64.;
                if units != f64::from(units as i32) || units < 0. {
                    return None;
                }
                StyleValue::Length(units as i32)
            }
            _ => return None,
        },
        K::FontSize => match patch.relative.get(id) {
            Some((Unit::Em, n)) if n >= 0. && n.is_finite() => StyleValue::Factor(n.to_bits()),
            Some((Unit::TextStyle(i), 1.)) => StyleValue::NamedFont(u16::from(i)),
            Some(_) => return None,
            None => {
                let units = f64::from(patch.font_size) * 64.;
                if units != f64::from(units as i32) || units < 0. {
                    return None;
                }
                StyleValue::Length(units as i32)
            }
        },
        K::FontWeight if (1..=1000).contains(&patch.font_weight) => {
            StyleValue::Keyword(patch.font_weight)
        }
        K::TextAlign => StyleValue::Keyword(patch.text_align as u16 + 1),
        K::Direction => StyleValue::Direction(match patch.direction {
            exact_kernel::Direction::Ltr => Direction::Ltr,
            exact_kernel::Direction::Rtl => Direction::Rtl,
        }),
        _ => return None,
    };
    Some(Declaration::Set(typed))
}

/// Resolve compiler-supplied geometry in the booting session's selected metric
/// column. A product embeds only the representable answers for its own literals.
pub fn metric(
    plan: &Plan,
    b: &BindingsRow,
    value: &Value,
    column: exact_kernel::style::metrics::Column,
) -> Option<StyleValue> {
    use exact_kernel::style::{metrics, StyleValue as K};
    if b.written {
        return None;
    }
    let id = exact_kernel::StyleId::from_bit(u32::from(b.id))?;
    let p = super::style_operand(id)?;
    if !box_values::supports(p) && id != exact_kernel::StyleId::FontWeight {
        return None;
    }
    let row = metrics::named(value.as_str()?)?;
    let input = match metrics::as_written(id, metrics::value(row, column))? {
        K::Number(n) => Value::Number(n),
        K::Text(s) => Value::str(&s),
        K::Auto => Value::str("auto"),
        K::Percent(n) => Value::str(&format!("{n}%")),
        _ => return None,
    };
    // Enum variants have compound Rust constructors. The metric product table
    // contains only the scalar geometry operands the solver reads.
    match parse(plan, b, &input)? {
        Declaration::Set(
            v @ (StyleValue::Length(_)
            | StyleValue::Percent(_)
            | StyleValue::Auto
            | StyleValue::Keyword(_)
            | StyleValue::Factor(_)),
        ) => Some(v),
        _ => None,
    }
}
