use crate::plan::Plan;
use exact_diag::Diagnostic;
use exact_kernel_style::{PropId, StyleId};
use exact_motion::{Property, SpringConfig, TimingFunction, TransitionProperty, Transitions};
use exact_plan::{BindingKind, EventKind, NodesId, Opcode};
use std::path::Path;
use std::{collections::BTreeMap, fmt::Write};

pub(crate) fn releases(plan: &Plan) -> bool {
    plan.view_handlers()
        .any(|handler| handler.event == EventKind::Heightrelease)
}

pub(crate) fn admit(
    plan: &Plan,
    map: &contract::SourceMap,
    app: &Path,
    snapshot: bool,
) -> Result<bool, Box<Diagnostic>> {
    checked(plan).as_ref().map_err(Clone::clone)
        .and_then(|drags| match drags.targets.first_key_value() {
            Some((&site, _)) if snapshot => Err((
                NodesId(site),
                "heightrelease needs a live document. Publish the sheet on a live route.".into(),
            )),
            present => Ok(present.is_some()),
        })
        .map_err(|(site, message)| {
            let range = crate::provenance::range(map, site.0 as usize, app);
            let mut error = crate::diagnostic::refusal(
                crate::diagnostic::STATIC,
                message,
                "Bind the target’s inline height to numeric state. Use transition values the publisher can determine from the binding.",
            );
            match range {
                Ok(range) => error.range = Some(range),
                Err(why) => error.message.push_str(&format!(" {why}")),
            }
            Box::new(error)
        })
}

#[derive(Default)]
pub(crate) struct HeightDrags {
    targets: BTreeMap<u32, Vec<Transitions>>,
    handles: BTreeMap<u32, u32>,
}

type Refusal = (NodesId, String);
pub(crate) type Checked = Result<HeightDrags, Refusal>;

fn checked<'a>(plan: &'a Plan<'_>) -> &'a Checked {
    plan.facts.height_drag.get_or_init(|| shape(plan))
}

fn shape(plan: &Plan) -> Checked {
    use crate::projection::props;
    let mut selected = HeightDrags::default();
    if !releases(plan)
        && !plan
            .view_bindings()
            .any(|b| b.kind == BindingKind::Prop && b.id == PropId::HeightDragFor as u16)
    {
        return Ok(selected);
    }
    for (site, node) in plan.view_nodes() {
        if !crate::regions::included(plan, node.parent, node.arm)
            || crate::bindings::dead_length_site(plan, &node)
        {
            continue;
        }
        let handle = NodesId(site as u32);
        let release = node
            .handlers
            .iter()
            .any(|id| plan.handler(id).event == EventKind::Heightrelease);
        let property = props::binding(plan, site, PropId::HeightDragFor);
        if release && property.is_none() && crate::events::node_has_gesture(plan, site) {
            continue;
        }
        let binding = match (release, property) {
            (true, Some(binding)) => binding,
            (false, None) => continue,
            (true, None) => return Err((handle, "heightrelease needs heightDragFor on the same handle. Add the target's quoted id.".into())),
            (false, Some(_)) => return Err((handle, "heightDragFor needs heightrelease on the same handle. Add an action that takes height and velocity.".into())),
        };
        let name = literal(plan, binding.expr).ok_or_else(|| {
            (
                handle,
                "heightDragFor must be a literal. Write the target's quoted id on the handle."
                    .into(),
            )
        })?;
        let mut targets = ancestors(plan, handle).filter(|id| {
            props::binding(plan, id.0 as usize, PropId::Id).and_then(|b| literal(plan, b.expr))
                == Some(name)
        });
        let target = targets.next().filter(|_| targets.next().is_none()).ok_or_else(|| (
            handle,
            "heightDragFor must name a strict ancestor with a literal id. Move the handle inside its target and write the same quoted id on both nodes.".into(),
        ))?;
        selected.handles.insert(handle.0, target.0);
        let std::collections::btree_map::Entry::Vacant(slot) = selected.targets.entry(target.0)
        else {
            continue;
        };
        let node = plan.node(target);
        let choices = match crate::mode::style(plan, &node, StyleId::Transition) {
            None => vec![Transitions::default()],
            Some(binding) => transition_choices(plan, target, &binding)?,
        };
        validate(plan, target, &choices)?;
        slot.insert(choices);
    }
    Ok(selected)
}

fn literal<'a>(plan: &'a Plan, code: exact_plan::Code) -> Option<&'a str> {
    let mut ops = exact_plan::bytecode::instructions(plan.code(code));
    let value = ops.next()?.ok()?;
    let end = ops.next()?.ok()?;
    (value.op == Opcode::Str && end.op == Opcode::Return && ops.next().is_none())
        .then(|| plan.str(exact_plan::StrId(value.args[0] as u32)))
}

fn transition_choices(
    plan: &Plan,
    target: NodesId,
    binding: &exact_plan::BindingsRow,
) -> Result<Vec<Transitions>, Refusal> {
    let node = plan.node(target);
    let scope = crate::projection::props::site_scope(plan, node.parent, node.arm);
    let mut words = std::collections::BTreeSet::new();
    if let Some(word) = literal(plan, binding.expr) {
        words.insert(word.to_owned());
    } else if let Some(value) = crate::bindings::fixed_value(plan, binding.expr) {
        let word = value
            .as_str()
            .ok_or_else(|| (target, "Height drag transition needs CSS text.".to_owned()))?;
        words.insert(word.to_owned());
    } else {
        crate::expr::finite(plan, binding.expr, &scope, &mut |value| {
            let word = value.as_str().ok_or("transition needs CSS text")?;
            words.insert(word.to_owned());
            Ok(String::new())
        }).map_err(|_| (target, "Height drag target transition needs a finite choice of CSS transitions. Write a literal or select between authored transitions.".into()))?;
    }
    let mut choices = Vec::new();
    for word in words {
        let transition = Transitions::parse(&word).map_err(|error| (target,
            format!("Height drag transition {word:?} is invalid ({error}). Write a valid CSS transition.")))?;
        if !choices.contains(&transition) {
            choices.push(transition);
        }
    }
    Ok(choices)
}

fn validate(plan: &Plan, target: NodesId, choices: &[Transitions]) -> Result<(), Refusal> {
    let node = plan.node(target);
    if crate::mode::style(plan, &node, StyleId::Height).is_none_or(|binding| {
        !binding.written || !crate::bindings::stops::binds_numeric_state(plan, binding.expr)
    }) {
        return Err((
            target,
            "Height drag target height must be an inline number bound to state. Write height=sheetPx using numeric state on the target.".into(),
        ));
    }
    for row in choices.iter().flat_map(|t| &t.0) {
        let property = css_property(row.property).map_err(|why| {
            (
                target,
                format!("Height drag transition {why}. Use a property the web publisher prints, such as height."),
            )
        })?;
        if let TimingFunction::Spring(config) = row.timing {
            if spring_segments(config).1 > MAX_SEGMENTS {
                return Err((
                    target,
                    format!("Height drag transition spring on {property} exceeds {MAX_SEGMENTS} CSS segments. Use a slower spring."),
                ));
            }
        }
    }
    Ok(())
}

fn ancestors<'a>(plan: &'a Plan, handle: NodesId) -> impl Iterator<Item = NodesId> + 'a {
    std::iter::successors(parent(plan, handle), |id| parent(plan, *id))
}

fn parent(plan: &Plan, id: NodesId) -> Option<NodesId> {
    let node = plan.node(id);
    crate::bindings::containing_node(plan, node.parent, node.arm)
}

pub(crate) fn selected<'a>(plan: &'a Plan<'_>) -> Option<&'a HeightDrags> {
    checked(plan)
        .as_ref()
        .ok()
        .filter(|drags| !drags.targets.is_empty())
}

pub(crate) fn attributes(plan: &Plan, site: NodesId, mut emit: impl FnMut(&str, u32)) {
    if let Some(shape) = selected(plan) {
        if shape.targets.contains_key(&site.0) {
            emit("data-exact-height-target", site.0);
        }
        if let Some(&target) = shape.handles.get(&site.0) {
            emit("data-exact-height-for", target);
        }
    }
}

impl HeightDrags {
    fn dynamic_choices(&self) -> impl Iterator<Item = &Transitions> {
        self.targets.values().filter(|v| v.len() > 1).flatten()
    }

    pub(crate) fn choice_declaration(
        &self,
        transition: &Transitions,
        css: &mut String,
    ) -> Result<(), String> {
        if let Some(choice) = self.dynamic_choices().position(|t| t == transition) {
            let held = held_transition(transition)?;
            write!(
                css,
                "--exact-height-choice:d{choice};--exact-height-hold:{held};"
            )
            .unwrap();
        }
        Ok(())
    }

    pub(crate) fn style(&self) -> Result<String, String> {
        let mut css = String::from(":where([data-exact-height-target]){box-sizing:border-box}:where([data-exact-height-handle]){touch-action:pan-x pinch-zoom}[data-exact-hold-height]{transition:height 0s!important}");
        for (target, choices) in &self.targets {
            let held = match choices.as_slice() {
                [only] => held_transition(only)?,
                _ => {
                    // A nested drawer starts with its own defaults even when a transition is omitted.
                    write!(css, r#":where([data-exact-height-target="{target}"]){{--exact-height-choice:none;--exact-height-hold:height 0s}}"#).unwrap();
                    "var(--exact-height-hold)".into()
                }
            };
            if held != "height 0s" {
                write!(css, r#"[data-exact-height-target="{target}"][data-exact-hold-height]{{transition:{held}!important}}"#).unwrap();
            }
        }
        Ok(css)
    }

    pub(crate) fn script(&self, out: &mut String) {
        let fixed = self.targets.iter().filter_map(|(target, choices)| {
            let [only] = choices.as_slice() else {
                return None;
            };
            Some((target.to_string(), only))
        });
        let varying = self
            .dynamic_choices()
            .enumerate()
            .map(|(i, t)| (format!("d{i}"), t));
        let mut configs = Vec::new();
        for (key, transitions) in fixed.chain(varying) {
            if let Some(height) = transitions.matching(Property::Height) {
                if let TimingFunction::Spring(config) = height.timing {
                    configs.push(format!(
                        "{key}:[{},{},{},{}]",
                        config.stiffness, config.damping, config.mass, height.delay
                    ));
                }
            }
        }
        if configs.is_empty() {
            return;
        }
        let varying = self.targets.iter().filter(|(_, choices)| choices.len() > 1);
        let reads_choice = varying.clone().next().is_some();
        configs.extend(varying.map(|(site, _)| format!("{site}:true")));
        use exact_motion::spring::{MAX_DURATION, REST_THRESHOLD, SAMPLE_RATE};
        let limit = (MAX_DURATION * SAMPLE_RATE) as u32;
        write!(
            out,
            "const heightSpringRate={SAMPLE_RATE},heightSpringLimit={limit},heightSpringRest={REST_THRESHOLD},heightSpringConfigs={{{}}};",
            configs.join(",")
        )
        .unwrap();
        if reads_choice {
            out.push_str("function heightSpringConfig(target){const config=heightSpringConfigs[target.dataset.exactHeightTarget];return config===true?heightSpringConfigs[getComputedStyle(target).getPropertyValue('--exact-height-choice').trim()]:config}");
        } else {
            out.push_str("function heightSpringConfig(target){return heightSpringConfigs[target.dataset.exactHeightTarget]}");
        }
        out.push_str(include_str!("height-drag-spring.js"));
    }
}

fn held_transition(transitions: &Transitions) -> Result<String, String> {
    let mut held = String::new();
    for row in &transitions.0 {
        if row.property != TransitionProperty::Property(Property::Height) {
            append_transition(&mut held, row)?;
        }
    }
    if !held.is_empty() {
        held.push(',');
    }
    held.push_str("height 0s");
    Ok(held)
}

pub(crate) fn transition_css(transitions: &Transitions, plan: &Plan) -> Result<String, String> {
    plan.facts.transition_css.set(true);
    if transitions.0.is_empty() {
        return Ok("none".into());
    }
    let mut css = String::new();
    for row in &transitions.0 {
        append_transition(&mut css, row)?;
    }
    Ok(css)
}

fn append_transition(css: &mut String, row: &exact_motion::Transition) -> Result<(), String> {
    use exact_motion::animation::easing_css;
    let property = css_property(row.property).map_err(|why| format!("style transition {why}"))?;
    let (duration, easing) = match &row.timing {
        TimingFunction::Easing(easing) => (row.duration, easing_css(easing)),
        TimingFunction::Spring(config) => resting_spring(*config).ok_or_else(|| {
            format!("style transition spring on {property} exceeds {MAX_SEGMENTS} CSS segments; use a slower spring")
        })?,
    };
    if !css.is_empty() {
        css.push(',');
    }
    write!(css, "{property} {duration}s {easing} {}s", row.delay).unwrap();
    Ok(())
}

fn css_property(property: TransitionProperty) -> Result<&'static str, String> {
    use crate::projection::styles::STYLES;
    let name = property.css_name();
    let printed = match property {
        TransitionProperty::Property(Property::TintColor) => {
            // Symbols and text use the computed colour as their ink.
            return Ok(crate::projection::styles::css_name(StyleId::TintColor));
        }
        TransitionProperty::Property(Property::Layout | Property::ShadowColor)
        | TransitionProperty::All => false,
        TransitionProperty::BorderColor => true,
        TransitionProperty::Property(_) => STYLES.iter().any(|&(_, css, _)| css == name),
    };
    if printed {
        Ok(name)
    } else {
        Err(format!(
            "property {name:?} needs a single projected animatable CSS property"
        ))
    }
}

const MAX_SEGMENTS: usize = 8192;

fn spring_segments(config: SpringConfig) -> (f64, usize) {
    let duration = config.settle_time(1.0, 0.0);
    let omega_squared = config.stiffness / config.mass;
    let friction = config.damping / config.mass;
    // From unit displacement, the nonincreasing energy bounds |x| by 1
    // and |x'| by omega. Linear interpolation errs by at most h² max|x''|/8.
    let acceleration = omega_squared + friction * omega_squared.sqrt();
    let segments = (duration * (acceleration / (8.0 * (0.49 / 400.0))).sqrt())
        .ceil()
        .max(1.0) as usize;
    (duration, segments)
}

fn resting_spring(config: SpringConfig) -> Option<(f64, String)> {
    let (duration, segments) = spring_segments(config);
    if segments > MAX_SEGMENTS {
        return None;
    }
    // CSS distributes unspecified positions evenly between 0% and 100%.
    // Six decimals contribute at most 0.0002px to a 400px interpolation.
    let mut curve = String::from("linear(0");
    for index in 1..=segments {
        let t = duration * index as f64 / segments as f64;
        let progress = 1.0 - config.sample(1.0, 0.0, t).displacement;
        write!(curve, ",{progress:.6}").unwrap();
    }
    // Duplicate the last input so the solver's snap takes effect at duration.
    curve.push_str(" 100%,1 100%)");
    Some((duration, curve))
}
