//! Input traits are resolved once; the host only assigns their typed UIKit projections.
use crate::dom::{SceneDom, SceneNode};
use crate::walk::{row, Sink};
use crate::*;
use exact_scene_schema::controls::ControlKind;
use exact_scene_schema::PropId;
use exact_style_api::css::{ColorValue, RowValue};
use exact_style_api::StyleId;
pub(crate) fn record<S: Sink>(kernel: &dyn SceneDom, n: &SceneNode<'_>, sink: &mut S) -> Refusal {
    if kind_of(n.node_type, ControlKind::of(n.node_type, &n.props)) != Some(Kind::Field) {
        return Ok(());
    }
    let p = &n.props;
    let ty = p.str(PropId::Type).unwrap_or("text").to_ascii_lowercase();
    let special = ["email", "url", "password"].contains(&ty.as_str());
    let cap = if special { "none" } else { p.str(PropId::Autocapitalize).unwrap_or("sentences") };
    let mode = p.str(PropId::InputMode).unwrap_or(match ty.as_str() {
        "password" => "text",
        other => other,
    });
    let hint =
        p.str(PropId::EnterKeyHint).unwrap_or(if ty == "search" { "search" } else { "done" });
    let mut tokens: Vec<_> = p
        .str(PropId::Autocomplete)
        .unwrap_or("on")
        .split_ascii_whitespace()
        .map(str::to_ascii_lowercase)
        .collect();
    let off = tokens == ["off"];
    if tokens.last().is_some_and(|s| s == "webauthn") {
        tokens.pop();
    }
    let field = tokens.pop().unwrap_or_else(|| "on".into());
    if ["tel", "email", "impp"].contains(&field.as_str()) || field.starts_with("tel-") {
        if tokens
            .last()
            .is_some_and(|t| ["home", "work", "mobile", "fax", "pager"].contains(&t.as_str()))
        {
            tokens.pop();
        }
    }
    if tokens.last().is_some_and(|t| t == "shipping" || t == "billing") {
        tokens.pop();
    }
    if tokens.last().is_some_and(|t| t.starts_with("section-") && t.len() > 8) {
        tokens.pop();
    }
    if !tokens.is_empty() {
        return Err(format!("autocomplete `{}` has invalid HTML autofill tokens; use one field token after its section and address/contact qualifiers",p.str(PropId::Autocomplete).unwrap()));
    }
    let content = if field == "on" {
        match ty.as_str() {
            "email" => "email",
            "password" => "current-password",
            _ => "on",
        }
    } else {
        &field
    };
    let coloured = n.style.mask.has(StyleId::PlaceholderColor);
    let (light, dark) = if coloured {
        match n.computed(StyleId::PlaceholderColor) { RowValue::ColorValue(value) => match value { ColorValue::Fixed(c) => (c.0,c.0), ColorValue::LightDark(l,d) => (l.0,d.0), _ => return Err("placeholder colour needs fixed or light-dark colours; use the sRGB colour space".into()) }, _ => unreachable!("placeholder colour has a colour codec") }
    } else {
        (0, 0)
    };
    let traits = FieldHints::new(
        n.id,
        field_capitalization(&cap.to_ascii_lowercase())?,
        field_keyboard(&mode.to_ascii_lowercase())?,
        field_returnkey(&hint.to_ascii_lowercase())?,
        field_content(content)?,
        u32::from(off || special || p.str(PropId::Autocorrect) == Some("off")),
        u32::from(off),
        u32::from(ty == "password"),
        u32::from(coloured),
        light,
        dark,
    );
    row(sink, traits, || p.str(PropId::Placeholder).unwrap_or_default().into())?;
    let _ = kernel;
    Ok(())
}
