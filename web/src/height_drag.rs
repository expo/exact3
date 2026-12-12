use crate::plan::Plan;
use exact_diag::Diagnostic;
use exact_kernel_style::{PropId, StyleId};
use exact_motion::{Property, SpringConfig, TimingFunction, TransitionProperty, Transitions};
use exact_plan::{BindingKind, EventKind, NodesId, Opcode, RegionKind, Value};
use std::fmt::Write;
use std::path::Path;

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
    shape(plan)
        .and_then(|shape| match shape {
            Some(shape) if snapshot => Err((
                shape.target,
                "heightrelease needs a live document. Publish the sheet on a live route.".into(),
            )),
            Some(shape) => validate(plan, shape).map(|()| true),
            None => Ok(false),
        })
        .map_err(|(site, message)| {
            let range = crate::provenance::range(map, site.0 as usize, app);
            let mut error = crate::diagnostic::refusal(
                crate::diagnostic::STATIC,
                message,
                "Use one sheet with inline numeric height. Omit the transition or write a quoted literal.",
            );
            match range {
                Ok(range) => error.range = Some(range),
                Err(why) => error.message.push_str(&format!(" {why}")),
            }
            Box::new(error)
        })
}

pub(crate) struct Shape {
    target: NodesId,
    transition: Transitions,
}

type Refusal = (NodesId, String);

fn shape(plan: &Plan) -> Result<Option<Shape>, Refusal> {
    use crate::projection::props;
    if !releases(plan)
        && !plan
            .view_bindings()
            .any(|b| b.kind == BindingKind::Prop && b.id == PropId::HeightDragFor as u16)
    {
        return Ok(None);
    }
    let mut selected: Option<Shape> = None;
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
        if release && property.is_none() && crate::motion::node_has_gesture(plan, site) {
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
        if selected
            .as_ref()
            .is_some_and(|shape| shape.target == target)
        {
            continue;
        }
        if selected.is_some() || repeats(plan, target) {
            return Err((target, "Height drag needs one target per document. Keep a single sheet with a heightDragFor handle.".into()));
        }
        let transition = crate::mode::style(plan, &plan.node(target), StyleId::Transition)
            .map_or(Some("none"), |b| literal(plan, b.expr))
            .ok_or_else(|| (
                target,
                "Height drag target transition must be constant. Write the transition as a quoted literal on the target.".into(),
            ))?;
        let transition = Transitions::parse(transition).map_err(|error| (
            target,
            format!("Height drag transition {transition:?} is invalid ({error}). Write a quoted CSS transition."),
        ))?;
        selected = Some(Shape { target, transition });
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

fn validate(plan: &Plan, shape: Shape) -> Result<(), Refusal> {
    let node = plan.node(shape.target);
    if crate::mode::style(plan, &node, StyleId::Height).is_none_or(|binding| {
        !binding.written || !crate::bindings::stops::binds_numeric_state(plan, binding.expr)
    }) {
        return Err((
            shape.target,
            "Height drag target height must be an inline number bound to state. Write height=sheetPx using numeric state on the target.".into(),
        ));
    }
    for row in &shape.transition.0 {
        let property = css_property(row.property).map_err(|why| {
            (
                shape.target,
                format!("Height drag transition {why}. Use a property the web publisher prints, such as height."),
            )
        })?;
        if let TimingFunction::Spring(config) = row.timing {
            if spring_segments(config).1 > MAX_SEGMENTS {
                return Err((
                    shape.target,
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

fn repeats(plan: &Plan, site: NodesId) -> bool {
    let (mut parent, mut arm) = (Some(site), None);
    let mut visit_panes = Vec::new();
    let mut tabs = None;
    loop {
        if let Some(id) = parent {
            let node = plan.node(id);
            if let Some(key) =
                crate::projection::props::binding(plan, id.0 as usize, PropId::NavigationKey)
            {
                let scope = crate::projection::props::site_scope(plan, node.parent, node.arm);
                visit_panes.extend(
                    exact_plan::bytecode::instructions(plan.code(key.expr))
                        .flatten()
                        .filter(|op| op.op == Opcode::LoadItem)
                        .filter_map(|op| scope.frame_region(op.args[0])),
                );
            }
            (parent, arm) = (node.parent, node.arm);
            continue;
        }
        let Some(id) = arm else {
            return false;
        };
        let region_id = plan.arm(id).region;
        let region = plan.region(region_id);
        if region.kind == RegionKind::Each && tabs != Some(region_id) {
            if let Some(router_tabs) = crate::route_scroll::entry_tabs(plan, region_id)
                .filter(|_| visit_panes.contains(&region_id))
            {
                // The active visit owns the target while covered panes are inert.
                tabs = router_tabs;
            } else if !crate::expr::constant(plan, region.subject, &crate::expr::Scope::default())
                .is_some_and(|value| matches!(value, Value::List(items) if items.len() <= 1))
            {
                return true;
            }
        }
        (parent, arm) = (region.parent, region.arm);
    }
}

pub(crate) fn selected<'a>(plan: &'a Plan<'_>) -> Option<&'a Shape> {
    plan.facts
        .height_drag
        .get_or_init(|| shape(plan).ok().flatten())
        .as_ref()
}

pub(crate) fn target(plan: &Plan, site: NodesId) -> bool {
    selected(plan).is_some_and(|shape| shape.target == site)
}

impl Shape {
    pub(crate) fn style(&self) -> Result<String, String> {
        let mut css = String::new();
        for row in &self.transition.0 {
            if row.property != TransitionProperty::Property(Property::Height) {
                append_transition(&mut css, row)?;
            }
        }
        if !css.is_empty() {
            css.push(',');
        }
        Ok(format!(
            ":where([data-exact-height-handle]){{touch-action:pan-x pinch-zoom}}[data-exact-hold-height]{{transition:{css}height 0s!important}}"
        ))
    }

    pub(crate) fn script(&self, out: &mut String) {
        let Some(height) = self.transition.matching(Property::Height) else {
            return;
        };
        let TimingFunction::Spring(config) = height.timing else {
            return;
        };
        use exact_motion::spring::{MAX_DURATION, REST_THRESHOLD, SAMPLE_RATE};
        let limit = (MAX_DURATION * SAMPLE_RATE) as u32;
        write!(
            out,
            "const heightSpringRate={SAMPLE_RATE},heightSpringLimit={limit},heightSpringRest={REST_THRESHOLD},heightSpringConfig=[{},{},{},{}];",
            config.stiffness, config.damping, config.mass, height.delay
        )
        .unwrap();
        out.push_str(include_str!("height-drag-spring.js"));
    }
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
