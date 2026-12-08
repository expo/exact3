use super::{guarded, navigation_shell, quote, transactional, Checked};
use crate::expr::{lower, Scope};
use crate::mode;
use crate::projection::props;
use crate::{census::Census, plan::Plan};
use exact_kernel::{NodeType, PropId, StyleId};
use exact_plan::{ArmsId, BindingKind, Code, NodesId};

#[allow(clippy::too_many_arguments)]
pub(super) fn emit(
    plan: &Plan,
    parent: Option<NodesId>,
    arm: Option<ArmsId>,
    census: &mut Census,
    scope: &Scope,
    split: bool,
    outlet_code: Option<Code>,
    outlet: &str,
    rows: &mut Vec<(u32, String)>,
) -> Checked<()> {
    let ink_reach = plan
        .facts
        .ink_boundaries
        .get_or_init(|| mode::ink_reach(plan))
        .as_ref()
        .map_err(Clone::clone)?;
    let prefix = census.fragment_mode.as_deref().unwrap_or("--exact-mode-");
    let ink = &format!("{prefix}c");
    let outlet_literal =
        outlet_code.and_then(|code| crate::routes::split::literal_value(plan, code));
    let document_root = crate::bindings::containing_node(plan, parent, arm).is_none();
    for (id, node) in plan.nodes_at(parent, arm) {
        let shape = plan
            .facts
            .shapes
            .get()
            .and_then(|shapes| shapes.site(id).map(|site| (shapes, site)));
        let node_site = id;
        let row_markup = crate::markup::row::children(plan, census, id, scope);
        let node_id = NodesId(id as u32);
        let retained_modes = mode::retained(plan);
        let folded = crate::mode::folded(plan, node_id);
        let boundary = folded.is_none() && mode::has_pin(plan, node_id);
        let (mode, tuples) = match folded {
            Some(tuple) => (String::new(), [tuple].into()),
            None => crate::mode::compose(plan, node_id, scope)?,
        };
        census.take(
            format!("node:{id}"),
            crate::active::events::reach::admit(plan, id),
            (),
        );
        let element_result = crate::projection::nodes::plan_element(plan, &node);
        let invalid_element = element_result.is_err();
        let (element, namespace) = census.take(
            format!("node:{id}"),
            element_result,
            ("div".into(), crate::projection::nodes::HTML),
        );
        let heading = census.take(format!("node:{id}"), heading_tag(plan, &node, scope), None);
        let tag = heading.as_deref().unwrap_or(&element);
        let text = |n: &exact_plan::NodesRow| n.node_type == NodeType::Text as u8;
        let run = text(&node) && mode::parent(plan, node_id).is_some_and(|p| text(&plan.node(p)));
        let tag = match run {
            true => crate::projection::nodes::inline_run(
                tag,
                node.bindings.iter().any(|b| {
                    let b = plan.binding(b);
                    b.kind == BindingKind::Prop && b.id == PropId::Href as u16
                }),
            ),
            false => tag,
        };
        census.input |= (tag == "input" && node.node_type != NodeType::Control as u8
            || matches!(tag, "select" | "input")
                && node
                    .handlers
                    .iter()
                    .any(|id| plan.handler(id).event == exact_plan::EventKind::Input))
            && node.handlers.len <= 1;
        census.events_multiple |= node.handlers.len > 1;
        let pressable = node.node_type == NodeType::Pressable as u8 && tag == "button";
        let editable_button = census.edit_scripts.is_some()
            && census.fragment.is_none()
            && tag == "button"
            && mode::style(plan, &node, StyleId::Appearance).is_some();
        census.editable_button_layout |= editable_button;
        let (mut attrs, mut text, mut press, mut inert) =
            (vec![], None, "null".to_string(), String::new());
        if crate::height_drag::target(plan, node_id) {
            attrs.push("'data-exact-height-target':''".into());
        }
        let mut style_parts = crate::bindings::styles::Parts::default();
        let mut split_key = None;
        let mut always_shown = false;
        let split_modal = split && crate::routes::split::modal(plan, id);
        if census.pointer.marks(id as u32) {
            let marker =
                shape.map_or_else(|| id.to_string(), |(_, site)| format!("s[{}]", site.level));
            attrs.push(format!("'data-exact-pointer':{marker}"));
        }
        let mut pin = String::new();
        if boundary && !mode::attached(plan, node_id) {
            if crate::window_mode::managed_pins(plan) {
                census.mode_children = true;
                let mode =
                    if crate::window_mode::floating_pins(plan) && mode::fixed_pin(plan, node_id) {
                        census.view_functions.constant(&mode, None)
                    } else {
                        mode
                    };
                pin = format!(",mode:{mode}");
            } else {
                attrs.push(format!("'data-exact-mode':{mode}"));
            }
        }
        let pins = crate::mode::attached_children(plan, node_id)
            .into_iter()
            .map(|child| {
                let (tuple, _) = crate::mode::compose(plan, child, scope)?;
                Ok(format!("['n{}'+k,{tuple}]", child.0))
            })
            .collect::<Checked<Vec<_>>>()?;
        let pins = if pins.is_empty() {
            String::new()
        } else {
            census.mode_children = true;
            let inputs = crate::bindings::inputs(plan, crate::mode::inputs(plan, node_id), scope)?;
            let body = format!("[{}]", pins.join(","));
            let value =
                crate::bindings::keep(plan, scope, &format!("'p{id}'"), inputs, &body, census);
            format!(",pins:{value}")
        };
        if plan.facts.authored_tab_keys.contains(&(id as u32)) {
            attrs.push("'data-exact-key':''".into());
        }
        if scope.instances && plan.router.is_some() && crate::routes::entry_frame(plan, &node) {
            attrs.push("'data-route-frame':k".into());
        }
        let mut scroll_frame = String::new();
        let default_css = crate::projection::nodes::default_css(
            NodeType::from_wire(node.node_type).ok_or("node kind beyond the schema")?,
            mode::style(plan, &node, StyleId::OverflowY).is_some(),
        );
        if !default_css.is_empty() {
            style_parts.static_css.push(quote(default_css));
        }
        if node.node_type == NodeType::Head as u8 {
            attrs.push("'data-head':true".into());
        }
        crate::sdui::publish::push_surface_attr(plan, node_site, &mut attrs);
        let demand = &ink_reach[id];
        let has_color = mode::style(plan, &node, StyleId::TextColor)
            .is_some_and(|b| crate::projection::nodes::keep_style(tag, b.id, b.written));
        let implied = demand.reads && !has_color;
        let fallback = if pressable { "unset" } else { "revert-layer" };
        let mut base = String::new();
        if pressable {
            attrs.push("type:\"button\"".into());
            let reset = crate::projection::RESET;
            base.push_str(if implied {
                reset.strip_suffix("color:inherit;").unwrap()
            } else {
                reset
            });
        }
        if demand.pin {
            attrs.push(format!("'data-exact-ink':{}", quote(fallback)));
            base.push_str(&mode::boundary_ink(plan, &tuples, ink, fallback, census));
        } else if implied {
            base.push_str(&format!("color:var({ink},{fallback});"));
        }
        if !base.is_empty() {
            style_parts.static_css.push(quote(&base));
        }
        let omitted_color = census.paint.is_some()
            && census
                .sites
                .get(id)
                .is_some_and(|site| crate::paint_edit::direct_omitted_color(site).is_some());
        let style_site = crate::bindings::styles::Site {
            scope,
            tuples: &tuples,
            tag,
            ink,
            demand,
            node_site,
            shaped: shape.is_some(),
            declares_defaults: heading.is_some() || pressable,
            omitted_color,
            root_background: parent.is_none(),
            document_root,
        };
        for id in node.bindings.iter() {
            let b = plan.binding(id);
            if props::inert_binding(&b)
                || crate::markup::row::source_binding(row_markup.is_some(), &b)
            {
                census.record(format!("binding {}", id.0), "script");
                continue;
            }
            let site = format!("binding:{}", id.0);
            let emitted = (|| -> Checked<()> {
                if invalid_element && b.id == PropId::ImageSource as u16 {
                    return Ok(());
                }
                // Only the projection that uses the value registers its retained factory.
                let read = |census: &mut Census| census.expression(plan, b.expr, scope, &site);
                let keep = |census: &mut Census, value: String| {
                    if shape.is_some() {
                        Ok(value)
                    } else {
                        crate::bindings::value(plan, b.expr, scope, id, value, census)
                    }
                };
                if b.kind == BindingKind::Style {
                    style_site.binding(plan, id, &b, census, &mut style_parts)?;
                } else if b.kind == BindingKind::Prop {
                    let prop = PropId::from_wire(b.id).ok_or("unknown property")?;
                    crate::routes::split::push_placeholder_attr(
                        split, plan, node_site, prop, &mut attrs,
                    );
                    if (prop == PropId::Destructive
                        && census
                            .unreachable_destructive
                            .contains(&NodesId(node_site as u32)))
                        || split && crate::routes::split::owns_property(plan, node_site, prop)
                    {
                        return Ok(());
                    }
                    let head = (node.node_type == NodeType::Head as u8)
                        .then(|| crate::head::field(prop))
                        .flatten();
                    let nav = matches!(prop, PropId::NavigationKey | PropId::NavigationBack);
                    let inert_key = prop == PropId::NavigationKey
                        && !outlet.is_empty()
                        && crate::routes::split::pane(plan, node_site);
                    let controlled =
                        || crate::projection::nodes::needs_control(plan, node_site, &node);
                    if head.is_none()
                        && !inert_key
                        && (nav
                            && (crate::routes::joined(plan)
                                || census.development && plan.router.is_some()
                                || plan
                                    .handlers
                                    .iter()
                                    .any(|h| h.event == exact_plan::EventKind::Navigate))
                            || prop == PropId::Value && tag == "select" && !controlled()
                            || prop == PropId::SemanticTag
                            || prop == PropId::ListRows && node.node_type == NodeType::List as u8
                            || prop == PropId::Type && matches!(tag, "progress" | "select")
                            || heading.is_some()
                                && matches!(
                                    prop,
                                    PropId::AccessibilityRole
                                        | PropId::AccessibilityHeadingLevel
                                        | PropId::FontShorthand
                                ))
                    {
                        return Ok(());
                    }
                    let inert_prop =
                        matches!(props::disposition(prop), props::Disposition::Inert(_));
                    if props::dataset(&b) {
                        let (value, errors) =
                            crate::expr::dataset::collect_dataset(plan, b.expr, scope);
                        for why in errors {
                            census.refuse(&site, why);
                        }
                        if !census.refusals.keys().any(|(owner, _)| owner == &site) {
                            attrs.push(format!("...{}", keep(census, value)?));
                        }
                        return Ok(());
                    }
                    let value = match (shape, prop) {
                        (Some(_), PropId::TestId) => "s[4]".into(),
                        (Some((shapes, site)), PropId::Text) => {
                            shapes.text(site, census.development)
                        }
                        _ if inert_prop => String::new(),
                        _ => read(census),
                    };
                    if census.refusals.keys().any(|(owner, _)| owner == &site) {
                        return Ok(());
                    }
                    if let Some(field) = head {
                        attrs.push(format!("'data-head-{field}':{}", keep(census, value)?));
                    } else if inert_key {
                        if let Some(index) = crate::route_scroll::frame(plan, b.expr, scope) {
                            scroll_frame = format!(",scrollFrame:items[{index}][0]");
                        }
                        let value = keep(census, value)?;
                        inert = format!(",inert:{value}!=={outlet}");
                        always_shown = outlet_literal.is_some_and(|key| {
                            crate::routes::split::literal_value(plan, b.expr) == Some(key)
                        });
                        if split {
                            attrs.push(format!("'data-route-top':{value}==={outlet}"));
                            if split_modal {
                                attrs.push(format!("'data-route-modal':{value}"));
                            }
                            if let Some(width) = crate::routes::split::width(plan, node_site) {
                                attrs.push(format!("'data-route-list':splitActive?'{width}':''"));
                                split_key = Some(value.clone());
                            }
                        }
                        if crate::routes::joined(plan) && !split && split_key.is_none() {
                            attrs.push(crate::routes::pane_attr(
                                plan,
                                node_site,
                                &format!("{value}!=={outlet}"),
                            ));
                        }
                    } else if prop == PropId::Text {
                        text = Some(keep(census, value)?);
                    } else if !(prop == PropId::AccessibilityRole
                        && ((pressable || editable_button && !b.written) && value == r#""button""#
                            || node.node_type == NodeType::Control as u8
                                && value == r#""progressbar""#)
                        || props::omitted(prop, &value)
                            && !(prop == PropId::Checked && controlled()))
                    {
                        attrs.push(props::expression_scoped(
                            plan,
                            node_site,
                            prop,
                            b.expr,
                            &value,
                            tag,
                            namespace,
                            scope,
                            || keep(census, value.clone()),
                        )?);
                    }
                } else {
                    return Err("resource binding projection".into());
                }
                Ok(())
            })();
            census.take(&site, emitted, ());
            if census.refusals.keys().any(|(owner, _)| owner == &site) {
                continue;
            }
            let key = format!("binding {}", id.0);
            if !census.drops(&key) {
                census.record(key, "script");
            }
        }
        let control = crate::control::row_kind(plan, id, &node);
        if crate::control::readonly(plan, id, &node) {
            attrs.push("readonly:''".into());
        }
        let crate::bindings::styles::Parts {
            static_css: mut styles,
            live_css: live_styles,
            declared,
            tokens,
            link_ink,
            paint_parts,
        } = style_parts;
        let layout = census
            .layout_defaults
            .mark(heading.is_some(), pressable, declared);
        if let Some(marker) = layout.filter(|_| !editable_button) {
            attrs.push(format!("'data-exact-layout':'{marker}'"));
        }
        let kind = props::literal(plan, id, PropId::Type);
        if control == 1
            && kind.as_deref() == Some("checkbox")
            && !props::has_prop(plan, id, PropId::Checked)
        {
            attrs.push("checked:null".into());
        }
        if props::stepped_range(plan, id) {
            attrs.retain(|a| !a.starts_with("min:"));
            attrs.insert(0, format!("min:{}", props::range_min(plan, id, scope)?));
        }
        if kind.as_deref() == Some("range") {
            attrs.sort_by_key(|a| usize::from(a.starts_with("value:")));
        }
        let mut choice = String::new();
        if let Some(site) = census.sites.get_mut(id) {
            if editable_button {
                site["button_layout"] = serde_json::json!(layout);
            }
            if let Some(selection) =
                crate::provenance::selection_expression(&census.selections, id, scope)?
            {
                if retained_modes {
                    choice = format!(",selection:()=>{selection}");
                } else {
                    attrs.push(format!("'data-selection':{selection}"));
                }
            }
            if let Some(tuple) = folded.filter(|_| !tokens.is_empty() && retained_modes) {
                site["tuple"] = crate::mode::words(plan, tuple).join(" ").into();
            }
            site["site"]["tokens"] = serde_json::json!(tokens.into_iter().collect::<Vec<_>>());
            let id_expr =
                shape.map_or_else(|| id.to_string(), |(_, site)| format!("s[{}]", site.level));
            attrs.push(format!("'data-site':{id_expr}"));
            let mut css = String::new();
            let mut parts = Vec::new();
            let mut paint_parts = paint_parts.into_iter().peekable();
            for (index, part) in styles.iter().enumerate() {
                if let Ok(part) = serde_json::from_str::<String>(part) {
                    let start = css.len();
                    css.push_str(&part);
                    if let Some((binding, _)) = paint_parts.next_if(|(_, part)| *part == index) {
                        parts.push((binding, start..css.len()));
                    }
                }
            }
            if let Some(paint) = &mut census.paint {
                paint.record(
                    id,
                    crate::paint_edit::Record {
                        css: css.clone(),
                        parts,
                    },
                    omitted_color,
                );
            }
            census.styles.insert(id, css);
            let suffix = link_ink.into_iter().chain(live_styles).collect::<Vec<_>>();
            attrs.push(format!(
                "style:{}",
                if suffix.is_empty() {
                    "''".into()
                } else {
                    suffix.join("+")
                }
            ));
        } else {
            styles.extend(live_styles);
            if !styles.is_empty() {
                attrs.push(format!("style:{}", styles.join("+")));
            }
        }
        let mut handlers = Vec::new();
        let mut mounted_action = None;
        let node_site = exact_plan::NodesId(id as u32);
        for id in node.handlers.iter() {
            let h = plan.handler(id);
            if plan.facts.cold_region.is_some() && h.event == exact_plan::EventKind::Navigate {
                continue;
            }
            if crate::routes::input(plan)
                && tag == "a"
                && crate::snapshot::navigation(plan, node_site, true)
            {
                let key = format!("handler {}", id.0);
                if !census.drops(&key) {
                    census.record(key, "markup");
                }
                census.emitted_handlers += 1;
                continue;
            }
            let site = format!("handler:{}", id.0);
            let gesture = matches!(
                h.event,
                exact_plan::EventKind::Press | exact_plan::EventKind::Submit
            ) && !crate::control::gesture_values::slots(plan).is_empty();
            let mut action_scope = scope.clone();
            action_scope.gesture = gesture;
            let (mut body, captures_row) =
                crate::commands::handler_body(plan, census, &action_scope, &h, node_site, &site);
            use exact_plan::EventKind::{Intersect, Reachstart};
            let in_window = match h.event {
                Reachstart => crate::list_window::pitch(plan, node_site).is_some(),
                Intersect => crate::list_window::owns_intersection(plan, node_site),
                _ => false,
            };
            let event = match crate::active::events::admit_for(h.event, in_window) {
                Ok(event) => {
                    if node.node_type == NodeType::Control as u8 {
                        crate::active::events::on_control(
                            event,
                            &props::literal(plan, node_site.0 as usize, PropId::Type)
                                .unwrap_or_default(),
                        )
                    } else {
                        event
                    }
                }
                Err(why) => {
                    census.refuse(&site, why);
                    continue;
                }
            };
            if census.development && plan.router.is_some() && tag == "a" {
                body = "e.preventDefault();".to_owned() + &body;
            }
            let extra = crate::active::events::extended(h.event);
            if extra
                || (h.event == exact_plan::EventKind::Input
                    && !(census.development || transactional(plan)))
            {
                let authored = h.args.len as usize;
                let count = (plan.action(h.action).params.len as usize)
                    .checked_sub(authored)
                    .ok_or("event arguments exceed action parameters")?;
                let values = crate::active::events::arguments(
                    event,
                    count,
                    event.carried == crate::active::events::Carried::Scroll
                        && crate::list_window::pitch(plan, node_site).is_some(),
                )?;
                let prefix = values
                    .iter()
                    .enumerate()
                    .map(|(i, v)| format!("const p{}={v};", authored + i))
                    .collect::<String>();
                body = prefix + &body;
            }
            if scope.instances && plan.facts.route_inputs.contains(&(id.0 as usize)) {
                body = crate::control_emission::routed_payload(h.args.len, &body);
            }
            let mode_arg = crate::window_mode::argument(plan);
            press = if let Some((shapes, _)) = shape {
                mounted_action = Some(shapes.action(&h, &body, mode_arg));
                "shapeDoor".into()
            } else {
                body = crate::expr::event_arguments(plan, census, &action_scope, &h, &site, body);
                if !(census.development || transactional(plan)) {
                    if scope.guarded_resource
                        || guarded(plan, None)
                        || crate::mutation::can_cycle_gates(plan)
                        || crate::routes::visit_state(plan)
                        || scope.instances
                            && crate::routes::wrap_direct_handlers(plan, census.development)
                    {
                        // The control writer settles a field whose edit this turn refuses.
                        format!("e=>{{e.stopPropagation();turn(({mode_arg})=>{{{body}}})}}")
                    } else {
                        format!("e=>{{e.stopPropagation();{}gates();render()}}", body)
                    }
                } else {
                    let body = if h.event == exact_plan::EventKind::Input {
                        format!(
                            "const p{}={};{body}",
                            h.args.len,
                            crate::active::events::arguments(event, 1, false)?[0]
                        )
                    } else {
                        body
                    };
                    let turn = format!("turn(({mode_arg})=>{{{body}}})");
                    let control_result = matches!(
                        h.event,
                        exact_plan::EventKind::Input | exact_plan::EventKind::Change
                    ) && !crate::control::admission::outside(plan);
                    if control_result {
                        crate::control::admission::writer();
                    }
                    format!(
                        "e=>{{e.stopPropagation();{}{turn}}}",
                        if control_result
                            || matches!(
                                h.event,
                                exact_plan::EventKind::Reachstart
                                    | exact_plan::EventKind::Reachend
                                    | exact_plan::EventKind::Hover
                            )
                        {
                            "return "
                        } else {
                            ""
                        }
                    )
                }
            };
            if captures_row {
                press = format!("(($ids)=>{press})($ids.slice())");
            }
            if node.handlers.len > 1 {
                handlers.push(format!(
                    "{{press:{press}{}}}",
                    crate::active::events::event_field(h.event)
                ));
            }
            let key = format!("handler {}", id.0);
            if !census.drops(&key) {
                census.record(key, "script");
            }
        }
        let shell = !outlet.is_empty() && navigation_shell(plan, NodesId(id as u32));
        let window = (!shell && split_key.is_none())
            .then(|| crate::list_window::pitch(plan, node_id))
            .flatten();
        if let Some(window) = window {
            census.list_windows.include(window);
            if !props::has_prop(plan, id, PropId::AccessibilityRole) {
                attrs.push("role:'list'".into());
            }
        }
        let mut shell_children = None;
        let content = if let Some(row) = row_markup {
            row
        } else if let Some(markup) = crate::markup::content(plan, id)? {
            format!("children:{}", markup.rows(id))
        } else if let Some(t) = text {
            format!("text:{t}")
        } else {
            let children = {
                let children = super::regions::nested(
                    plan,
                    Some(node_id),
                    plan.node_arm(node_id),
                    census,
                    scope,
                    split,
                )?;
                let children = crate::drawing::children(plan, &node, id, scope, census, children);
                let children = if tag == "select" {
                    format!(
                        "[{{tag:'option',key:'b{id}'+k,attrs:{{'data-control-blank':'',role:'none',hidden:'',disabled:''}},text:''}},...{children}]"
                    )
                } else {
                    children
                };
                let children = if tag == "select" || boundary {
                    crate::bindings::options(plan, id, scope, children, census)?
                } else {
                    children
                };
                let children = if shell {
                    shell_children = Some(children);
                    inert = ",inert:children.every(row=>row.inert===true)".into();
                    if crate::routes::joined(plan) {
                        attrs.push(crate::routes::pane_attr(
                            plan,
                            id,
                            "children.every(row=>row.inert===true)",
                        ));
                    }
                    if split {
                        let top = if crate::viewport_list::enabled(plan) {
                            crate::viewport_list::TOP
                        } else {
                            "row.attrs['data-route-top']===true"
                        };
                        attrs.push(format!("'data-route-top':children.some(row=>{top})"));
                    }
                    "children".into()
                } else {
                    children
                };
                let property = |prop: PropId| {
                    node.bindings
                        .iter()
                        .map(|b| plan.binding(b))
                        .find(|b| b.kind == BindingKind::Prop && b.id == prop as u16)
                        .map(|b| lower(plan, b.expr, scope))
                        .transpose()
                };
                match property(PropId::Virtualized)? {
                    Some(_) if window.is_some() => children,
                    Some(enabled) => {
                        let estimate =
                            property(PropId::EstimatedItemHeight)?.unwrap_or("32".into());
                        if crate::viewport_list::enabled(plan) {
                            format!(
                                "viewportStyleRows({children},({enabled})?'content-visibility:auto;contain-intrinsic-size:auto '+({estimate})+'px;flex-shrink:0;':'')"
                            )
                        } else {
                            format!(
                                "{children}.map(row=>({{...row,attrs:{{...row.attrs,style:(row.attrs.style||'')+(({enabled})?'content-visibility:auto;contain-intrinsic-size:auto '+({estimate})+'px;flex-shrink:0;':'')}}}}))"
                            )
                        }
                    }
                    None => {
                        if shell {
                            children
                        } else {
                            crate::bindings::hidden(
                                plan,
                                id,
                                scope,
                                if always_shown { "" } else { &inert },
                                split_key.is_some(),
                                children,
                                census,
                            )?
                        }
                    }
                }
            };
            if let Some(key) = &split_key {
                format!(
                    "...routeSplitView('s{id}'+k,{key}==={outlet}||splitActive&&routeSplitMedia.matches,shown=>{children})"
                )
            } else {
                format!("children:{children}")
            }
        };
        census.emitted_handlers += if node.handlers.len > 1 {
            handlers.len()
        } else {
            usize::from(press != "null")
        };
        let interaction = if let Some(action) = mounted_action {
            format!(",press:{press},action:{action},site:s,instance:k")
        } else if node.handlers.len > 1 {
            format!(",events:[{}]", handlers.join(","))
        } else if crate::routes::enabled(plan) && plan.handlers.is_empty() {
            String::new()
        } else {
            format!(",press:{press}")
        };
        let event = node
            .handlers
            .iter()
            .next()
            .map(|id| plan.handler(id).event)
            .filter(|kind| {
                node.handlers.len == 1
                    && (crate::active::events::extended(*kind)
                        || (*kind == exact_plan::EventKind::Press
                            && node.node_type == NodeType::Control as u8
                            && matches!(tag, "input" | "select"))
                        || (*kind == exact_plan::EventKind::Input
                            && !(census.development || transactional(plan))))
            })
            .map(crate::active::events::event_field)
            .unwrap_or_default();
        let key = shape.map_or_else(
            || format!("'n{id}'+k"),
            |(_, site)| format!("'n'+s[{}]+k", site.level),
        );
        let split_row = if split_key.is_some() {
            ",split:splitActive"
        } else {
            ""
        };
        let window = window
            .map(|window| window.row_fields(plan))
            .unwrap_or_default();
        let draft = "";
        let focus = crate::focus::row(plan, id);
        let row = format!(
            "{{tag:'{tag}'{}{},key:{key},attrs:{{{}}},{content}{interaction}{event}{inert}{split_row}{scroll_frame}{choice}{pins}{pin}{window}{draft}{focus}}}",
            if namespace == crate::projection::nodes::SVG {
                format!(",ns:{}", quote(namespace))
            } else {
                String::new()
            },
            ["", ",control:1", ",control:2"][control as usize],
            attrs.join(",")
        );
        let row = if let Some(key) = split_key {
            format!("((splitActive)=>({row}))(routeSplitRoot({key}))")
        } else {
            row
        };
        let row = match shell_children {
            Some(children) if scope.flat => {
                let env = crate::shapes::environment(plan, scope);
                let mut params = vec!["children".to_owned(), "k".to_owned()];
                params.extend(env);
                let factory = census
                    .view_functions
                    .declare(&params.join(","), &format!("return {row}"));
                format!("{factory}({children},{})", params[1..].join(","))
            }
            Some(children) => format!("((children)=>({row}))({children})"),
            None => row,
        };
        let row = if crate::active::events::form(plan, &node) {
            format!("{{tag:'form',key:'f{id}'+k,attrs:{{novalidate:''}},children:[{row}]}}")
        } else {
            row
        };
        let order = plan.node_order(node_id);
        if let Some((shapes, site)) = shape {
            if let Some(row) = shapes.row(site, row) {
                rows.push((order, row));
            }
            continue;
        }
        let row = crate::bindings::row(plan, id, scope, row, census)?;
        rows.push((order, row));
    }
    Ok(())
}

fn heading_tag(plan: &Plan, node: &exact_plan::NodesRow, scope: &Scope) -> Checked<Option<String>> {
    let mut props = exact_kernel::PropList::default();
    for id in node.bindings.iter() {
        let b = plan.binding(id);
        if b.kind != BindingKind::Prop
            || ![
                PropId::AccessibilityRole as u16,
                PropId::AccessibilityHeadingLevel as u16,
            ]
            .contains(&b.id)
        {
            continue;
        }
        let value = match crate::lowering::lower(plan, b.expr).map(|body| body.value) {
            Ok(crate::lowering::Expr::Number(n)) => exact_plan::Value::Number(n),
            Ok(crate::lowering::Expr::Text(s)) => exact_plan::Value::str(&s),
            _ if b.id == PropId::AccessibilityRole as u16 => {
                let mut scope = scope.clone();
                scope.finite_items = true;
                crate::expr::finite(plan, b.expr, &scope, &mut |role| match role.as_str() {
                    Some(role) if role != "heading" => Ok(String::new()),
                    _ => Err("A heading role needs constant heading metadata".into()),
                })?;
                continue;
            }
            _ => return Err("Heading levels need constant numbers".into()),
        };
        let (id, value) =
            exact_runner::bridge::prop_value(b.id, &value).map_err(|e| format!("{e:?}"))?;
        props.set(id, value);
    }
    crate::projection::heading_tag(&props)
}
