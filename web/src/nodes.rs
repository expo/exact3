//! Every generated kind has a web disposition. The element's namespace is
//! data in both the static markup and the live row (LLP 1172.011 E3).
use exact_plan::{BindingKind, EventKind, NodesRow};
use exact_scene_schema::{controls::ControlKind, dom::PropList};
use exact_scene_schema::{NodeType, PropId};
use exact_style_api::StyleId;

pub(crate) const SVG: &str = "http://www.w3.org/2000/svg";
pub(crate) const HTML: &str = "http://www.w3.org/1999/xhtml";
pub(crate) const TIME_REFUSAL: &str = "live time formatting needs locale, zone and scheduled updates; use text with formatted content";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Disposition {
    Element(&'static str, &'static str),
    Behaviour(&'static str),
    NotYet(&'static str),
}

pub(crate) fn default_css(kind: NodeType, explicit_overflow: bool) -> &'static str {
    match (kind, explicit_overflow) {
        (NodeType::List | NodeType::ScrollView, false) => "overflow-y:auto;",
        (NodeType::Canvas, _) => crate::drawing::WRAPPER,
        _ => "",
    }
}

pub(crate) const fn disposition(kind: NodeType) -> Disposition {
    use Disposition::*;
    use NodeType::*;
    match kind {
        View | Text | ScrollView | List => Element("div", HTML),
        Image => Element("img", HTML),
        TextInput => Element("input", HTML),
        Pressable | Control => Element("button", HTML),
        Svg | SvgViewport => Element("svg", SVG),
        SvgGroup => Element("g", SVG),
        SvgPath => Element("path", SVG),
        SvgPolyline => Element("polyline", SVG),
        SvgPolygon => Element("polygon", SVG),
        SvgCircle => Element("circle", SVG),
        SvgLine => Element("line", SVG),
        SvgRect => Element("rect", SVG),
        SvgEllipse => Element("ellipse", SVG),
        SvgDefs => Element("defs", SVG),
        SvgLinearGradient => Element("linearGradient", SVG),
        SvgRadialGradient => Element("radialGradient", SVG),
        SvgStop => Element("stop", SVG),
        SvgUse => Element("use", SVG),
        SvgSymbol => Element("symbol", SVG),
        SvgClipPath => Element("clipPath", SVG),
        SvgText => Element("text", SVG),
        SvgTSpan => Element("tspan", SVG),
        SvgMarker => Element("marker", SVG),
        SvgMask => Element("mask", SVG),
        SvgPattern => Element("pattern", SVG),
        SvgForeignObject => Element("foreignObject", SVG),
        SvgFilter => Element("filter", SVG),
        SvgFe => NotYet("filter primitives need their fe tag and lighting child cases"),
        Head => Element("template", HTML),
        NativeView => Behaviour("a native module needs its own web implementation"),
        Canvas => Behaviour("a drawing surface needs its renderer and lifecycle"),
        WebView => NotYet("an embedded document needs its navigation and message policy"),
        Video => NotYet("media needs its playback and completion policy"),
    }
}

pub(crate) fn is_void(tag: &str) -> bool {
    matches!(tag, "input" | "img" | "hr")
}

pub(crate) fn keep_style(tag: &str, id: u16, written: bool) -> bool {
    match (tag, written) {
        (_, true) => true,
        ("option", false) => id != StyleId::Display as u16,
        ("hr", false) => false,
        _ => true,
    }
}

/// Native control selection is a row, shared by cold and live projection.
pub(crate) const fn control_row(kind: ControlKind) -> Disposition {
    use ControlKind::*;
    use Disposition::*;
    match kind {
        Button => Element("button", HTML),
        Progress | ProgressBar => Element("progress", HTML),
        Select => Element("select", HTML),
        Checkbox | Switch => Element("input", HTML),
        Range => Element("input", HTML),
        Radio => Behaviour("radio needs controlled group selection; use a select"),
        File => Behaviour("file needs picker and file-record delivery; use a file-capable host"),
        Date | Time | DateTimeLocal => Behaviour(
            "calendar inputs need their value and accessibility projection; use a text input",
        ),
    }
}

pub(crate) fn element(kind: NodeType, props: &PropList) -> Result<(&str, &str), String> {
    super::props::editor_scope(kind == NodeType::Control, props.contains(PropId::Editable))?;
    let Disposition::Element(tag, ns) = disposition(kind) else {
        let why = match disposition(kind) {
            Disposition::Behaviour(why) | Disposition::NotYet(why) => why,
            Disposition::Element(..) => unreachable!(),
        };
        return Err(format!("{kind:?} projection: {why}"));
    };
    if kind == NodeType::Image
        && props
            .str(PropId::ImageSource)
            .is_some_and(|s| s.starts_with("symbol:"))
    {
        super::props::symbol(props.str(PropId::ImageSource).unwrap())?;
        return Ok(("svg", SVG));
    }
    if kind == NodeType::Control {
        let control = exact_scene_schema::controls::ControlKind::of(kind, props)
            .expect("a control has its kind");
        return match control_row(control) {
            Disposition::Element(tag, ns) => Ok((tag, ns)),
            Disposition::Behaviour(why) | Disposition::NotYet(why) => {
                Err(format!("control {control:?} projection: {why}"))
            }
        };
    }
    if kind == NodeType::Pressable && props.str(PropId::Href).is_some() {
        return Ok(("a", HTML));
    }
    if let Some(semantic) = props.str(PropId::SemanticTag) {
        if kind == NodeType::TextInput && semantic == "textarea" {
            return Ok(("textarea", HTML));
        }
        if semantic == "time" {
            return Err(TIME_REFUSAL.into());
        }
        if ns != HTML
            || !matches!(
                semantic,
                "a" | "option"
                    | "hr"
                    | "main"
                    | "section"
                    | "article"
                    | "aside"
                    | "nav"
                    | "header"
                    | "footer"
                    | "dialog"
                    | "progress"
                    | "ul"
                    | "ol"
                    | "li"
                    | "span"
                    | "table"
                    | "caption"
                    | "form"
                    | "thead"
                    | "tbody"
                    | "tfoot"
                    | "tr"
                    | "th"
                    | "td"
            )
        {
            return Err(format!("semantic element {semantic} needs its web cases"));
        }
        return Ok((semantic, ns));
    }
    Ok((tag, ns))
}

fn changing_inputs(plan: &crate::plan::Plan, codes: Vec<exact_plan::Code>) -> bool {
    crate::active::walk(plan, codes).iter().any(|op| {
        op.op == exact_plan::Opcode::LoadResource
            || op.op == exact_plan::Opcode::LoadSlot
                && (plan.router == Some(exact_plan::SlotsId(op.args[0] as u32))
                    || plan.actions.iter().any(|a| {
                        crate::active::access(plan, a.body, exact_plan::Opcode::StoreSlot)
                            .contains(&(op.args[0] as u32))
                    }))
    })
}
fn changing_control_membership(
    plan: &crate::plan::Plan,
    parent: Option<exact_plan::NodesId>,
    arm: Option<exact_plan::ArmsId>,
) -> bool {
    match (parent, arm) {
        (Some(id), _) => {
            let n = plan.node(id);
            changing_control_membership(plan, n.parent, n.arm)
        }
        (_, Some(id)) => {
            let r = plan.region(plan.arm(id).region);
            changing_inputs(plan, vec![r.subject, r.key])
                || changing_control_membership(plan, r.parent, r.arm)
        }
        _ => false,
    }
}

pub(crate) fn needs_control(
    plan: &crate::plan::Plan,
    site: usize,
    node: &exact_plan::NodesRow,
) -> bool {
    let Ok((tag, _)) = plan_element(plan, node) else {
        return false;
    };
    if tag != "select" && !(tag == "input" && node.node_type == NodeType::Control as u8) {
        return false;
    }
    if node.handlers.iter().any(|id| {
        matches!(
            plan.handler(id).event,
            exact_plan::EventKind::Input
                | exact_plan::EventKind::Change
                | exact_plan::EventKind::Press
        )
    }) || bound_value(plan, node)
    {
        return true;
    }
    tag == "select"
        && (changing_control_membership(plan, node.parent, node.arm)
            || changing_inputs(
                plan,
                crate::bindings::codes(plan, Some(exact_plan::NodesId(site as u32)), node.arm).0,
            ))
}

pub(crate) fn bound_value(plan: &crate::plan::Plan, node: &NodesRow) -> bool {
    node.bindings.iter().any(|id| {
        let binding = plan.binding(id);
        let property = PropId::from_wire(binding.id);
        binding.kind == exact_plan::BindingKind::Prop
            && matches!(property, Some(PropId::Value | PropId::Checked))
            && !crate::vm_code::is_literal(plan, plan.code(binding.expr))
    })
}

/// A text field the control writer owns: one with a bound value or a handler,
/// on a page that links the writer.
pub(crate) fn managed_text(plan: &crate::plan::Plan, node: &exact_plan::NodesRow) -> bool {
    node.node_type == NodeType::TextInput as u8
        && (bound_value(plan, node) || !node.handlers.is_empty())
        && controlled(plan)
}

/// Whether any turn can run on the page.
pub(crate) fn turns(plan: &crate::plan::Plan) -> bool {
    !plan.handlers.is_empty()
        || !plan.resources.is_empty()
        || !plan.timers.is_empty()
        || !plan.mutations.is_empty()
        || (crate::routes::enabled(plan) && crate::routes::stateful(plan))
}

/// A text field that writes: a reader receives its edits, or a turn can change
/// the value the app gives it (LLP 1172.011.000 §7). A field with only a
/// press, key, focus or blur handler, or bound on a page where no turn runs, is
/// the platform's alone and selects no writer.
pub(crate) fn written_text(plan: &crate::plan::Plan, node: &exact_plan::NodesRow) -> bool {
    node.node_type == NodeType::TextInput as u8
        && (reads_control(plan, node) || bound_value(plan, node) && turns(plan))
}

/// Whether the page has a control that only the turn runtime can write.
pub(crate) fn discrete_control(plan: &crate::plan::Plan) -> bool {
    plan.view_nodes().any(|(site, node)| {
        crate::regions::included(plan, node.parent, node.arm)
            && (needs_control(plan, site, &node) || turned_textarea(plan, &node))
    })
}

/// A multiline field whose value, readers or membership can change after the page opens.
fn turned_textarea(plan: &crate::plan::Plan, node: &NodesRow) -> bool {
    textarea(plan, node)
        && (bound_value(plan, node)
            || reads_control(plan, node)
            || !plan.resources.is_empty()
            || changing_control_membership(plan, node.parent, node.arm))
}

/// Whether the page links the control writer: it has a control that writes.
/// The writer is then the only code that assigns a control's value.
pub(crate) fn controlled(plan: &crate::plan::Plan) -> bool {
    *plan.facts.shared.controlled.get_or_init(|| {
        plan.view_nodes().any(|(site, node)| {
            crate::regions::included(plan, node.parent, node.arm)
                && (needs_control(plan, site, &node)
                    || written_text(plan, &node)
                    || turned_textarea(plan, &node))
        })
    })
}

pub(crate) fn textarea(plan: &crate::plan::Plan, node: &NodesRow) -> bool {
    node.node_type == NodeType::TextInput as u8
        && plan_element(plan, node).is_ok_and(|(tag, _)| tag == "textarea")
}

pub(crate) fn reads_control(plan: &crate::plan::Plan, node: &NodesRow) -> bool {
    node.handlers.iter().any(|id| {
        matches!(plan.handler(id).event, EventKind::Input | EventKind::Change)
            || plan.facts.route_inputs.contains(&(id.0 as usize))
    })
}

pub(crate) fn unread_control(plan: &crate::plan::Plan, site: usize, node: &NodesRow) -> bool {
    !reads_control(plan, node) && needs_control(plan, site, node)
}

pub(crate) fn scoped_ids(plan: &crate::plan::Plan) -> bool {
    plan.view_nodes().any(|(site, n)| {
        crate::admission::repeated(plan, n.parent, n.arm)
            && n.bindings.iter().any(|b| {
                let b = plan.binding(b);
                b.kind == exact_plan::BindingKind::Prop
                    && (b.id == PropId::AlertPart as u16
                        || (b.id == PropId::Id as u16
                            && super::props::idref::repeated_id(plan, site).is_some()))
            })
    })
}

/// Specialise the live DOM projection from the plan's selected operations.
pub(crate) fn runtime(
    plan: &crate::plan::Plan,
    html: &mut String,
    development: bool,
) -> Result<usize, String> {
    let mut prefix = 0;
    let image_values = plan.view_bindings().any(|b| {
        b.kind == exact_plan::BindingKind::Prop
            && b.id == PropId::ImageSource as u16
            && !crate::expr::lower(plan, b.expr, &Default::default())
                .is_ok_and(|v| serde_json::from_str::<String>(&v).is_ok())
    });
    let href_values = plan.bindings.iter().any(|b| {
        b.kind == exact_plan::BindingKind::Prop
            && b.id == PropId::Href as u16
            && !crate::expr::lower(plan, b.expr, &Default::default())
                .is_ok_and(|v| serde_json::from_str::<String>(&v).is_ok())
    });
    if plan.view_nodes().any(|(i, n)| {
        if plan.facts.cold_region.is_some()
            && !crate::control::admission::outside(plan)
            && !crate::regions::included(plan, n.parent, n.arm)
        {
            return false;
        }
        (n.node_type == NodeType::Control as u8
            && plan_element(plan, &n).is_ok_and(|(tag, _)| tag == "input"))
            || n.node_type == NodeType::TextInput as u8
                && super::props::literal(plan, i, PropId::Type).is_some_and(|t| {
                    !["text", "search", "url", "tel", "password"].contains(&t.as_str())
                })
    }) && (development
        || crate::resource::transactional(plan)
        || crate::routes::enabled(plan) && crate::routes::stateful(plan))
    {
        *html = crate::active::events::replace_once(
            html,
            "if(fresh&&row.tag==='input')node.setSelectionRange",
            "if(fresh&&row.tag==='input'&&node.selectionStart!==null)node.setSelectionRange",
        )?;
    }
    let mut helpers = String::new();
    if image_values && html.contains("$image(") {
        helpers.push_str(&super::props::image_runtime());
    }
    if href_values && html.contains("$href(") {
        helpers.push_str(&super::props::href_runtime());
    }
    if !helpers.is_empty() {
        let anchor = "<script>(()=>{";
        if html
            .strip_prefix(anchor)
            .is_none_or(|body| body.starts_with(anchor))
        {
            return Err("Restore one standalone activation wrapper for URL helpers".into());
        }
        html.insert_str(anchor.len(), &helpers);
        prefix = helpers.len();
    }
    if html.contains("'data-symbol':") {
        hook(
            html,
            "else patch(node,row.children);",
            "else if(row.attrs['data-symbol']){if(node.innerHTML!==row.attrs['data-symbol'])node.innerHTML=row.attrs['data-symbol'];}else patch(node,row.children);",
            "symbol contents",
        )?;
    }
    let svg = html.contains("'data-symbol':")
        || plan.view_nodes().any(|(_, n)| {
            NodeType::from_wire(n.node_type)
                .is_some_and(|kind| matches!(disposition(kind), Disposition::Element(_, SVG)))
        });
    if svg {
        let from = "document.createElement(row.tag)";
        hook(
            html,
            from,
            "row.ns?document.createElementNS(row.ns,row.tag):document.createElement(row.tag)",
            "SVG live projection",
        )?;
    }
    let presence = plan.view_bindings().any(|b| {
        b.kind == exact_plan::BindingKind::Prop
            && PropId::from_wire(b.id).is_some_and(super::props::is_presence)
            && (!crate::vm_code::instructions(plan.code(b.expr)).all(|i| {
                i.is_ok_and(|i| {
                    matches!(i.op, exact_plan::Opcode::Bool | exact_plan::Opcode::Return)
                })
            }) || b.id == PropId::Inert as u16 && crate::routes::joined(plan))
    });
    if presence {
        let from = "if(node.getAttribute(name)!==String(value))node.setAttribute(name,value);";
        hook(html,from,"if(value===null)node.removeAttribute(name);else if(node.getAttribute(name)!==String(value))node.setAttribute(name,value);","boolean projection")?;
    }
    Ok(prefix)
}

/// Element selection is fixed at build. An authored link still selects an
/// anchor when its destination is live. A routed text editor may switch
/// between text and password while remaining the same element.
pub(crate) fn plan_element(
    plan: &crate::plan::Plan,
    node: &exact_plan::NodesRow,
) -> Result<(String, &'static str), String> {
    super::props::editor_scope(
        node.node_type == NodeType::Control as u8,
        node.bindings.iter().any(|id| {
            let b = plan.binding(id);
            b.kind == exact_plan::BindingKind::Prop && b.id == PropId::Editable as u16
        }),
    )?;
    let mut props = PropList::new();
    for b in node
        .bindings
        .iter()
        .map(|b| plan.binding(b))
        .filter(|b| b.kind == exact_plan::BindingKind::Prop)
    {
        let id = PropId::from_wire(b.id).ok_or("unknown property")?;
        if id == PropId::Href {
            props.set(id, "".into());
        }
        if id == PropId::ImageSource {
            if let Ok(crate::lowering::Body {
                value: crate::lowering::Expr::Text(value),
                ..
            }) = crate::lowering::lower(plan, b.expr)
            {
                if value.starts_with("symbol:") {
                    props.set(id, value.into());
                }
            }
        }
        if matches!(id, PropId::Type | PropId::SemanticTag) {
            let value = match crate::lowering::lower(plan, b.expr) {
                Ok(crate::lowering::Body {
                    value: crate::lowering::Expr::Text(value),
                    ..
                }) => value,
                _ if id == PropId::Type
                    && node.node_type == NodeType::TextInput as u8
                    && plan.router.is_some() =>
                {
                    continue;
                }
                other => {
                    other?;
                    return Err(format!("element selection needs constant {}", id.name()));
                }
            };
            props.set(id, value.into());
        }
    }
    let kind = NodeType::from_wire(node.node_type).ok_or("unknown node kind")?;
    if kind == NodeType::Image
        && props.str(PropId::ImageSource).is_none()
        && node.bindings.iter().any(|id| {
            let b = plan.binding(id);
            b.kind == exact_plan::BindingKind::Style && b.id == StyleId::TintColor as u16
        })
    {
        return Err(super::props::RASTER_TINT.into());
    }
    let kind = if plan.facts.drawings.admits(plan, node) {
        NodeType::View
    } else {
        kind
    };
    let (tag, ns) = element(kind, &props)?;
    Ok((tag.into(), if ns == SVG { SVG } else { HTML }))
}

fn hook(text: &mut String, from: &str, to: &str, name: &str) -> Result<(), String> {
    *text = crate::active::events::replace_once(text, from, to)
        .map_err(|_| format!("{name} needs exactly one hook; restore its runtime anchor"))?;
    Ok(())
}

pub(crate) fn extra_attributes(
    node: exact_engine_api::host_seams::web_runtime::WebNodeRef<'_>,
    kernel: &exact_engine_api::host_seams::web_runtime::WebDom,
) -> String {
    node.parent
        .and_then(|id| kernel.select_chosen(id))
        .filter(|c| c.view == node.id)
        .map_or(String::new(), |_| " selected".into())
}

pub(crate) fn heading_tag(
    plan: &crate::plan::Plan,
    node: &NodesRow,
    scope: &crate::expr::Scope,
) -> Result<Option<String>, String> {
    let mut is_heading = false;
    let mut level: Option<u8> = None;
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
        match crate::lowering::lower(plan, b.expr).map(|body| body.value) {
            Ok(crate::lowering::Expr::Number(n))
                if b.id == PropId::AccessibilityHeadingLevel as u16 =>
            {
                if !n.is_finite() || n.fract() != 0.0 || !(1.0..=6.0).contains(&n) {
                    return Err("Heading level must be 1 to 6".into());
                }
                level = Some(n as u8);
            }
            Ok(crate::lowering::Expr::Text(s)) if b.id == PropId::AccessibilityRole as u16 => {
                is_heading = s == "heading";
            }
            _ if b.id == PropId::AccessibilityRole as u16 => {
                let mut scope = scope.clone();
                scope.finite_items = true;
                crate::expr::finite(plan, b.expr, &scope, &mut |role| match role.as_str() {
                    Some(role) if role != "heading" => Ok(String::new()),
                    _ => Err("A heading role needs constant heading metadata".into()),
                })?;
            }
            _ => return Err("Heading levels need constant numbers".into()),
        }
    }
    Ok(if is_heading {
        Some(format!("h{}", level.unwrap_or(2)))
    } else {
        level.map(|n| format!("h{n}"))
    })
}
