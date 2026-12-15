use crate::plan::Plan;

pub(crate) fn surface_paint(
    plan: &Plan,
    census: &mut crate::census::Census,
    site: usize,
    binding: exact_plan::BindingsRow,
    property: &str,
    text: &str,
) -> Result<(), String> {
    use exact_kernel_style::StyleId;
    let parts = contract_lower::part_colors::components(property, text)?;
    let tuples = crate::mode::control_tuples(plan, exact_plan::NodesId(site as u32));
    let color = exact_plan::BindingsRow {
        kind: exact_plan::BindingKind::Style,
        id: StyleId::TextColor as u16,
        ..binding
    };
    let mut colors = Vec::new();
    for part in parts {
        let (leaf, _) =
            crate::mode::leaf(plan, &color, &exact_plan::Value::str(part), &tuples, census)?;
        census.paired_paint |= leaf.paired;
        let css = leaf
            .text
            .strip_prefix("color:")
            .and_then(|s| s.strip_suffix(';'))
            .ok_or("expected a color declaration")?;
        colors.push(css.to_owned());
    }
    let value = if colors.is_empty() {
        "auto".into()
    } else {
        colors.join(" ")
    };
    let rule = census.control_paint.entry(site).or_default();
    use std::fmt::Write;
    let owner = format!(r#"[data-exact-control="{site}"]"#);
    if property == "scrollbar-color" {
        write!(
            rule,
            "@media (forced-colors:none){{{owner}{{scrollbar-color:{value}}}}}"
        )
        .unwrap();
    } else {
        // Each originating element inherits its nearest selection theme, including a field's editor.
        let var = format!("--exact-selection-{property}");
        write!(rule, "@media (forced-colors:none){{{owner}{{{var}:{value}}}:where({owner},{owner} *)::selection{{{property}:var({var})}}}}").unwrap();
    }
    Ok(())
}

pub(crate) fn part_rule(plan: &Plan, name: &str, value: &str) -> Result<(), String> {
    let Some(&(part, _, property)) = contract_lower::dataset::PAINT_PARTS
        .iter()
        .find(|&&(_, key, _)| name.strip_prefix("data-") == Some(key))
    else {
        return Ok(());
    };
    if !contract_lower::dataset::part_value(property, value) {
        return Err(format!("invalid {part}"));
    }
    let mut rules = plan.facts.part_rules.borrow_mut();
    if property == "transition" {
        for pseudo in ["::-webkit-slider-thumb", "::-moz-range-thumb"] {
            rules.insert(format!("@media (prefers-reduced-motion:no-preference) and (forced-colors:none){{input[{name}=\"{value}\"]{pseudo}{{transition:{value}}}}}"));
        }
    } else if property == "box-shadow" {
        // Active wins over hover regardless of the order of the collected rules.
        let state = match part.split_once("::").map(|(state, _)| state) {
            Some(":active") => ":enabled:active",
            Some(":hover") => ":enabled:where(:hover)",
            _ => "",
        };
        for pseudo in ["::-webkit-slider-thumb", "::-moz-range-thumb"] {
            rules.insert(format!("@media (forced-colors:none){{input[{name}=\"{value}\"]{state}{pseudo}{{box-shadow:{value}}}}}"));
        }
    } else if part.starts_with("::slider-") {
        let scalar = if matches!(property, "height" | "width") {
            format!("{}px", value.strip_suffix("px").unwrap_or(value))
        } else {
            value.to_owned()
        };
        rules.insert(format!(
            "input[{name}=\"{value}\"]{{--{}:{scalar}}}",
            &name[5..]
        ));
        rules.insert(include_str!("slider.css").trim().to_owned());
    } else if part.starts_with("::color-swatch ") {
        let input = format!("input[type=color][{name}=\"{value}\"]");
        let size = value.strip_suffix("px").unwrap_or(value);
        rules.insert(format!(
            "{input}::-webkit-color-swatch-wrapper{{padding:0}}"
        ));
        for pseudo in ["::-webkit-color-swatch", "::-moz-color-swatch"] {
            rules.insert(format!("{input}{pseudo}{{{property}:{size}px}}"));
        }
    } else {
        rules.insert(format!(
            "dialog[{name}=\"{value}\"]::backdrop{{{property}:{value}}}"
        ));
    }
    Ok(())
}
