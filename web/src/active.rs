//! Only live text dependencies and admitted action bodies enter the activation closure.
#[path = "events.rs"]
pub(crate) mod events;
use crate::lowering::{lower, parameters, Expr, Stage};
use crate::plan::Plan;
use exact_kernel_style::{NodeType, PropId};
use exact_plan::{BindingKind, EventKind, HandlersId, NodesId, Opcode, TypeKind, TypesId};
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

type Writes = Vec<(u32, Expr)>;

struct Handler {
    event: EventKind,
    writes: Writes,
    checks: Vec<Rc<Expr>>,
    argument: Option<Argument>,
    staging: Vec<Stage>,
    temporaries: Vec<usize>,
    derives: Vec<usize>,
}

struct Argument {
    value: Expr,
    staging: Vec<Stage>,
    name: Option<String>,
}

struct DeriveGuard {
    id: usize,
    value: Expr,
    staging: Vec<Stage>,
    reads: BTreeSet<u32>,
    numeric: bool,
}

impl Handler {
    fn input(&self) -> bool {
        self.event == EventKind::Input
    }
}

#[derive(Default)]
pub(crate) struct Active {
    bindings: BTreeMap<(u32, PropId), Expr>,
    handlers: BTreeMap<(u32, u32), Handler>,
    slots: BTreeMap<u32, Expr>,
    empty_text: BTreeSet<u32>,
    derive_guards: Option<Vec<DeriveGuard>>,
    /// Managed text inputs, each with its literal starting value when it has one.
    controls: BTreeMap<u32, Option<String>>,
}

/// Whether the small script can carry every turn of a plan whose text inputs the control writer owns.
pub(crate) fn admits_text_plan(plan: &Plan) -> bool {
    let form = form(plan);
    if !(form || plan.regions.is_empty())
        || !plan.timers.is_empty()
        || !plan.resources.is_empty()
        || plan.router.is_some()
        || !plan.fetches.is_empty()
        || !plan.mutations.is_empty()
    {
        return false;
    }
    let mut probe = Active::default();
    let mut census = crate::census::Census::default();
    for (site, node) in plan.nodes.iter().enumerate() {
        if node.node_type == NodeType::TextInput as u8 {
            if crate::projection::props::has_prop(plan, site, PropId::Editable) {
                return false;
            }
            if node.handlers.iter().any(|id| {
                let event = plan.handler(id).event;
                !(matches!(event, EventKind::Input | EventKind::Change)
                    || form && event == EventKind::Submit)
            }) {
                return false;
            }
        }
        probe.node(plan, NodesId(site as u32), false, false, form, &mut census);
        if !census.refusals.is_empty() {
            return false;
        }
    }
    true
}

pub(crate) fn numeric(plan: &Plan, ty: TypesId) -> bool {
    let ty = plan.type_(ty);
    ty.kind == TypeKind::Number
        || ty.kind == TypeKind::Option
            && ty
                .elem
                .is_some_and(|elem| plan.type_(elem).kind == TypeKind::Number)
}

pub(crate) fn in_region(plan: &Plan, mut node: exact_plan::NodesRow) -> bool {
    loop {
        if node.arm.is_some() {
            return true;
        }
        let Some(parent) = node.parent else {
            return false;
        };
        node = plan.node(parent);
    }
}

/// A form may stay independent when its turns use only the scalar emitter.
pub(crate) fn form(plan: &Plan) -> bool {
    *plan.facts.direct_form.get_or_init(|| {
        if plan.router.is_some()
            || !plan.handlers.iter().any(|h| {
                h.event == EventKind::Submit
                    && crate::lowering::extended(plan, plan.action(h.action).body)
            })
            || plan
                .regions
                .iter()
                .any(|r| [r.subject, r.key].into_iter().any(|c| reads_state(plan, c)))
            || crate::derive::needs_transaction(plan)
        {
            return false;
        }
        let mut active = Active::default();
        let mut census = crate::census::Census::default();
        for (id, node) in plan.nodes.iter().enumerate() {
            let events = || node.handlers.iter().map(|h| plan.handler(h).event);
            if !events().all(|event| match event {
                EventKind::Press => crate::projection::nodes::plan_element(plan, &node)
                    .is_ok_and(|(tag, _)| tag == "button"),
                EventKind::Input | EventKind::Submit => node.node_type == NodeType::TextInput as u8,
                _ => false,
            }) || node.handlers.len > 1
                && !(node.handlers.len == 2
                    && events().any(|event| event == EventKind::Input)
                    && events().any(|event| event == EventKind::Submit))
            {
                return false;
            }
            let marked = active.node(plan, NodesId(id as u32), false, false, true, &mut census);
            if !census.refusals.is_empty() || marked && in_region(plan, node) {
                return false;
            }
        }
        true
    })
}

impl Active {
    pub fn node(
        &mut self,
        plan: &Plan,
        site: NodesId,
        anchor: bool,
        empty: bool,
        form: bool,
        census: &mut crate::census::Census,
    ) -> bool {
        let node = plan.node(site);
        let owner = format!("node:{}", site.0);
        let mut marked = false;
        let is_text_input = node.node_type == NodeType::TextInput as u8;
        if is_text_input && crate::projection::nodes::managed_text(plan, &node) {
            self.controls.insert(site.0, None);
            marked = true;
        }
        for id in node.bindings.iter() {
            let binding = plan.binding(id);
            if crate::projection::props::inert_binding(&binding)
                || crate::projection::props::dataset(&binding)
                || crate::bindings::fixed_style(plan, &binding)
            {
                census.record(format!("binding {}", id.0), "markup");
                continue;
            }
            let value_prop =
                binding.kind == BindingKind::Prop && binding.id == PropId::Value as u16;
            if is_text_input && value_prop {
                if let (Some(slot), Ok(Expr::Text(literal))) = (
                    self.controls.get_mut(&site.0),
                    lower(plan, binding.expr).map(|body| body.value),
                ) {
                    *slot = Some(literal);
                }
            }
            match self.binding(plan, &binding) {
                Ok(Some((PropId::Src, _))) if node.node_type != NodeType::WebView as u8 => {
                    census.refuse(&owner, "active src outside a preview frame");
                }
                Ok(Some((PropId::Value, _))) if !is_text_input => {
                    census.refuse(&owner, "active input value outside a text input");
                }
                Ok(Some((prop, value))) => {
                    if empty && prop == PropId::Text {
                        self.empty_text.insert(site.0);
                    }
                    self.bindings.insert((site.0, prop), value);
                    marked = true;
                }
                Ok(None) => {}
                Err(why) => census.refuse(&owner, why),
            }
        }
        let event_shape = if form {
            Ok(())
        } else {
            crate::census::Census::one_handler(node.handlers.len)
        };
        if let Err(why) = &event_shape {
            census.refuse(&owner, why);
        }
        for id in node.handlers.iter() {
            if crate::snapshot::navigation(plan, site, anchor) {
                census.record(format!("handler {}", id.0), "markup");
                continue;
            }
            match self.handler(plan, id) {
                Ok(handler) if event_shape.is_ok() => {
                    self.handlers.insert((site.0, id.0), handler);
                    marked = true;
                }
                Ok(_) => {}
                Err(why) => census.refuse(&owner, why),
            }
        }
        marked
    }

    fn binding(
        &mut self,
        plan: &Plan,
        binding: &exact_plan::BindingsRow,
    ) -> Result<Option<(PropId, Expr)>, String> {
        // Static expressions are rendered by the runner.
        let body = match lower(plan, binding.expr) {
            Ok(body) => body,
            Err(_) if !reads_state(plan, binding.expr) => return Ok(None),
            Err(why) => return Err(crate::lowering::refusals(plan, binding.expr, why)),
        };
        let mut slots = BTreeSet::new();
        body.value.slots(&mut slots);
        if !body.writes.is_empty() {
            return Err("a binding writes state".into());
        }
        if slots.is_empty() {
            return Ok(None);
        }
        let Some(
            prop @ (PropId::Text
            | PropId::Value
            | PropId::ImageSource
            | PropId::Src
            | PropId::AccessibilityInvalid),
        ) = (binding.kind == BindingKind::Prop)
            .then(|| PropId::from_wire(binding.id))
            .flatten()
        else {
            return Err(
                "active binding beyond text, input value, image or preview source, or aria-invalid"
                    .into(),
            );
        };
        self.keep(plan, &slots)?;
        Ok(Some((prop, body.value)))
    }

    fn handler(&mut self, plan: &Plan, id: HandlersId) -> Result<Handler, String> {
        let handler = plan.handler(id);
        let event = events::admit(handler.event)?;
        let action = plan.action(handler.action);
        let mut checks = Vec::new();
        let mut argument = None;
        let uses = || {
            crate::active::walk(plan, vec![action.body])
                .iter()
                .filter(|i| i.op == Opcode::LoadParam && i.args[0] == 0)
                .count()
        };
        let args = match (
            handler.args.len,
            action.params.len,
            handler.event == EventKind::Input,
        ) {
            (0, 0, false) => vec![],
            (1, 1, false) => {
                let code = plan.arg(handler.args.iter().next().unwrap()).expr;
                let body = parameters(plan, code, &[]).map_err(|why| {
                    format!(
                        "an event handler argument: {}",
                        crate::lowering::refusals(plan, code, why)
                    )
                })?;
                if !body.writes.is_empty() {
                    return Err("an event handler argument writes state".into());
                }
                checks.extend(body.checks);
                let param = plan.param(action.params.iter().next().unwrap());
                let name = plan.str(param.name);
                let name = (!name.starts_with('@')
                    && numeric(plan, param.ty)
                    && body.value.arithmetic()
                    && !body.value.finite_by_construction())
                .then(|| name.to_owned());
                if !body.staging.is_empty() || name.is_some() || uses() > 1 {
                    let value = body.value;
                    let captured = Expr::Parameter(Rc::new(value.clone()), name.is_some());
                    argument = Some(Argument {
                        value,
                        staging: body.staging,
                        name,
                    });
                    vec![captured]
                } else {
                    vec![body.value]
                }
            }
            (0, 1, _)
                if matches!(
                    event.carried,
                    events::Carried::Text | events::Carried::Control | events::Carried::Key
                ) && plan
                    .type_(plan.param(action.params.iter().next().unwrap()).ty)
                    .kind
                    == exact_plan::TypeKind::String =>
            {
                if uses() > 1 {
                    argument = Some(Argument {
                        value: Expr::Input,
                        staging: Vec::new(),
                        name: None,
                    });
                    vec![Expr::Parameter(Rc::new(Expr::Input), false)]
                } else {
                    vec![Expr::Input]
                }
            }
            _ => return Err("an event handler beyond one scalar parameter".into()),
        };
        let body = parameters(plan, action.body, &args).map_err(|why| {
            format!(
                "an event handler: {}",
                crate::lowering::refusals(plan, action.body, why)
            )
        })?;
        if !matches!(body.value, Expr::Unit) || body.writes.is_empty() {
            return Err("an event handler needs state assignments".into());
        }
        let mut slots = BTreeSet::new();
        for (id, expr) in &body.writes {
            slots.insert(*id);
            expr.slots(&mut slots);
        }
        checks.extend(body.checks);
        if let Some(argument) = &argument {
            argument.value.slots(&mut slots);
            for stage in &argument.staging {
                stage.dependencies(&mut slots);
            }
        }
        for stage in &body.staging {
            stage.dependencies(&mut slots);
        }
        for check in &checks {
            check.slots(&mut slots);
        }
        let guards = self.derive_guards.get_or_insert_with(|| {
            plan.derives
                .iter()
                .enumerate()
                .filter(|(_, d)| d.owner.is_none() && !d.unsettled)
                .filter_map(|(id, d)| {
                    let body = parameters(plan, d.body, &[]).ok()?;
                    let numeric = numeric(plan, d.ty) && body.value.arithmetic();
                    if !numeric && body.temporaries.is_empty() {
                        return None;
                    }
                    let mut reads = BTreeSet::new();
                    body.value.slots(&mut reads);
                    for stage in &body.staging {
                        stage.dependencies(&mut reads);
                    }
                    Some(DeriveGuard {
                        id,
                        value: body.value,
                        staging: body.staging,
                        reads,
                        numeric,
                    })
                })
                .collect()
        });
        let derives: Vec<_> = guards
            .iter()
            .enumerate()
            .filter(|(_, guard)| body.writes.iter().any(|(id, _)| guard.reads.contains(id)))
            .map(|(id, guard)| {
                slots.extend(&guard.reads);
                id
            })
            .collect();
        self.keep(plan, &slots)?;
        Ok(Handler {
            event: handler.event,
            writes: body.writes,
            checks,
            argument,
            staging: body.staging,
            temporaries: body.temporaries,
            derives,
        })
    }

    fn keep(&mut self, plan: &Plan, ids: &BTreeSet<u32>) -> Result<(), String> {
        for id in ids {
            let slot = &plan.slots[*id as usize];
            let body = lower(plan, slot.init)?;
            if slot.persist
                || !matches!(body.value, Expr::Number(_) | Expr::Text(_) | Expr::Bool(_))
                || !body.writes.is_empty()
            {
                return Err("active state needs a scalar literal initializer".into());
            }
            self.slots.insert(*id, body.value);
        }
        Ok(())
    }

    pub fn script(
        &self,
        plan: &Plan,
        cold: crate::control::ColdControls,
        census: &mut crate::census::Census,
    ) -> Result<String, String> {
        if self.handlers.is_empty() && self.controls.is_empty() {
            return Ok(String::new());
        }
        let guards = self.derive_guards.as_deref().unwrap_or_default();
        let written: BTreeSet<_> = self
            .handlers
            .values()
            .flat_map(|handler| &handler.writes)
            .map(|(id, _)| *id)
            .collect();
        let bindings: BTreeMap<_, _> = self
            .bindings
            .iter()
            .filter(|((node, prop), value)| {
                let mut reads = BTreeSet::new();
                value.slots(&mut reads);
                !reads.is_disjoint(&written)
                    || (*prop == PropId::Value && self.controls.contains_key(node))
            })
            .collect();
        let mut reached = BTreeSet::new();
        for (id, value) in self.handlers.values().flat_map(|handler| &handler.writes) {
            reached.insert(*id);
            value.slots(&mut reached);
        }
        for handler in self.handlers.values() {
            if let Some(argument) = &handler.argument {
                argument.value.slots(&mut reached);
                for stage in &argument.staging {
                    stage.dependencies(&mut reached);
                }
            }
            for check in &handler.checks {
                check.slots(&mut reached);
            }
            for stage in &handler.staging {
                stage.dependencies(&mut reached);
            }
            for id in &handler.derives {
                reached.extend(&guards[*id].reads);
            }
        }
        for value in bindings.values() {
            value.slots(&mut reached);
        }
        let mut helpers = crate::expr::Helpers::default();
        let mut js = "const r=document.currentScript.parentElement;".to_string();
        let mut buttons = self
            .handlers
            .iter()
            .filter(|(_, h)| h.event == EventKind::Press);
        let single = buttons
            .next()
            .map(|((id, _), _)| *id)
            .filter(|_| cold.press && !cold.reader && !cold.submit && buttons.next().is_none());
        if single.is_none() {
            js.push_str(&cold.activation());
        }
        let control_hooks = (!self.controls.is_empty()).then(|| {
            let mut hooks =
                crate::control::Hooks::for_plan(plan, plan, false, census.fragment.is_some());
            hooks.presses = cold.ordered();
            hooks.cold_ime = cold.reader;
            if hooks.input_text() && self.controls.len() == 1 {
                hooks.text_node = self.controls.keys().next().copied();
            }
            hooks
        });
        if let Some(hooks) = &control_hooks {
            js.push_str("const hidden=false;");
            js.push_str(&hooks.activation()?);
            js.push_str(&hooks.bootstrap(false, false)?);
        }
        if bindings
            .keys()
            .any(|(_, prop)| *prop == PropId::ImageSource)
        {
            js.push_str(&crate::projection::props::image_runtime(plan));
        }
        for (id, init) in self.slots.iter().filter(|(id, _)| reached.contains(id)) {
            census.record(format!("slot {id}"), "script");
            js.push_str(&format!("let s{id}={};", init.js()));
        }
        let nodes: BTreeSet<_> = self
            .handlers
            .keys()
            .map(|(node, _)| node)
            .chain(bindings.keys().map(|(node, _)| node))
            .chain(self.controls.keys())
            .collect();
        for id in nodes {
            js.push_str(&format!(
                "const n{id}=r.querySelector('[data-{}=\"{id}\"]');",
                crate::projection::props::ACTIVE_SITE_WORD
            ));
            if self.empty_text.contains(id) {
                js.push_str(&format!("n{id}.append(document.createTextNode(''));"));
            }
        }
        let compact_form = form(plan);
        // The control writer delivers a managed text input's own input and change.
        let written_control = |node: &u32, event: EventKind| {
            self.controls.contains_key(node)
                && matches!(event, EventKind::Input | EventKind::Change)
        };
        if compact_form {
            js.push_str(&events::direct_form_runtime());
        } else if self.handlers.iter().any(|((node, _), handler)| {
            !written_control(node, handler.event) && events::extended(handler.event)
        }) {
            js.push_str(&events::runtime(plan, false));
        }
        for ((node, id), handler) in &self.handlers {
            let input = handler.input();
            let writes = &handler.writes;
            let control_node = written_control(node, handler.event);
            let extended = !control_node && events::extended(handler.event);
            let key = format!("handler {id}");
            if census.drops(&key) {
                continue;
            }
            if control_node {
                let slot = if handler.event == EventKind::Change {
                    "_change"
                } else {
                    "_input"
                };
                js.push_str(&format!("n{node}.{slot}=e=>{{e.stopPropagation();"));
            } else if extended {
                let row = events::admit(handler.event).expect("admitted event");
                let callback = if row.carried == events::Carried::Key {
                    "raw=>{const e={target:{value:raw.key},stopPropagation:()=>raw.stopPropagation()};"
                } else {
                    "e=>{"
                };
                js.push_str(&format!(
                    "attachEvent(n{node},{{{},press:{callback}e.stopPropagation();",
                    events::event_field(handler.event).trim_start_matches(',')
                ));
            } else {
                js.push_str(&format!("n{node}.onclick=e=>{{e.stopPropagation();"));
            }
            let derives = || handler.derives.iter().map(|id| &guards[*id]);
            let proposed = writes.iter().map(|(id, _)| *id).collect();
            let temps: Vec<_> = writes
                .iter()
                .enumerate()
                .map(|(i, (id, _))| {
                    if writes[i + 1..].iter().any(|(next, _)| next == id) {
                        format!("v{id}_{i}")
                    } else {
                        format!("v{id}")
                    }
                })
                .collect();
            let finite_writes = writes.iter().zip(&temps).filter(|((id, value), _)| {
                matches!(self.slots[id], Expr::Number(_)) && value.arithmetic()
            });
            let guarded = finite_writes.clone().next().is_some() || !handler.derives.is_empty();
            let named_checks = finite_writes
                .clone()
                .any(|((_, value), _)| !value.finite_by_construction())
                || derives().any(|guard| {
                    !guard.staging.is_empty() || !guard.value.finite_by_construction()
                });
            let mut earlier = BTreeSet::new();
            let needs_snapshot = writes.iter().any(|(id, value)| {
                let mut reads = BTreeSet::new();
                value.slots(&mut reads);
                let depends = !reads.is_disjoint(&earlier);
                if !matches!(value, Expr::Slot(slot) if slot == id) {
                    earlier.insert(*id);
                }
                depends
            });
            let trapping = named_checks
                || !handler.temporaries.is_empty()
                || handler
                    .argument
                    .as_ref()
                    .is_some_and(|arg| arg.name.is_some() || !arg.staging.is_empty());
            let staged = needs_snapshot || trapping || guarded;
            for value in writes
                .iter()
                .map(|(_, value)| value)
                .chain(derives().map(|guard| &guard.value))
            {
                value.helpers(&mut helpers);
            }
            let refusal = || {
                let verdict = if census.development {
                    " r.exact.verdict='CommitRefused'"
                } else if control_node && !crate::control::admission::outside(plan) {
                    crate::control::admission::writer();
                    " 'CommitRefused'"
                } else {
                    ""
                };
                // A refused edit is settled by the control writer when its delivery ends.
                format!("return{verdict};")
            };
            for check in &handler.checks {
                check.helpers(&mut helpers);
                js.push_str(&format!("if(!{}){}", check.js(), refusal()));
            }
            if trapping {
                js.push_str("try{");
            }
            let finite = |helpers: &mut crate::expr::Helpers, value: &str, name: &str| {
                *helpers = helpers.with(crate::expr::Helper::Finite);
                format!("finite({value},{});", crate::resource::quote(name))
            };
            if let Some(argument) = &handler.argument {
                for stage in &argument.staging {
                    stage.emit(&mut js, &mut helpers, &[], &[], &BTreeSet::new());
                }
                argument.value.helpers(&mut helpers);
                js.push_str(&format!("var p0={};", argument.value.js()));
                if let Some(name) = &argument.name {
                    js.push_str(&finite(&mut helpers, "p0", name));
                }
            }
            if trapping && !handler.staging.is_empty() {
                for stage in &handler.staging {
                    stage.emit(&mut js, &mut helpers, writes, &temps, &BTreeSet::new());
                }
            } else if staged {
                for ((_, value), temp) in writes.iter().zip(&temps) {
                    js.push_str(&format!("const {temp}={};", value.js()));
                }
            }
            if guarded && !trapping {
                let values = finite_writes
                    .map(|(_, temp)| temp.clone())
                    .chain(derives().map(|guard| guard.value.js_at(&proposed)))
                    .collect::<Vec<_>>();
                let check = if values.len() == 1 {
                    format!("isFinite({})", values[0])
                } else {
                    format!("[{}].every(isFinite)", values.join(","))
                };
                js.push_str(&format!("if(!{check}){}", refusal()));
            } else if trapping {
                for ((id, _), temp) in finite_writes {
                    js.push_str(&finite(
                        &mut helpers,
                        temp,
                        plan.str(plan.slots[*id as usize].name),
                    ));
                }
                for guard in derives() {
                    let id = guard.id;
                    if !guard.staging.is_empty() {
                        js.push_str(&format!("function d{id}(){{"));
                        for stage in &guard.staging {
                            stage.emit(&mut js, &mut helpers, &[], &[], &proposed);
                        }
                    }
                    if guard.numeric {
                        js.push_str(&finite(
                            &mut helpers,
                            &guard.value.js_at(&proposed),
                            plan.str(plan.derives[id].name),
                        ));
                    }
                    if !guard.staging.is_empty() {
                        js.push_str(&format!("}}d{id}();"));
                    }
                }
            }
            if trapping && census.development {
                js.push_str("r.exact.verdict='Accepted';");
            }
            for (id, value) in writes {
                js.push_str(&format!(
                    "s{id}={};",
                    if staged { format!("v{id}") } else { value.js() }
                ));
            }
            if trapping {
                js.push_str(&format!(
                    "}}catch(error){{if(error.message!=='StringTooLong'&&!error.message.startsWith('NonFiniteValue '))throw error;{}}}",
                    refusal()
                ));
            }
            let settling_text = control_node
                && control_hooks
                    .as_ref()
                    .is_some_and(crate::control::Hooks::input_text);
            let delivery_node = node;
            for ((node, prop), value) in &bindings {
                let mut reads = BTreeSet::new();
                value.slots(&mut reads);
                if writes.iter().any(|(id, _)| reads.contains(id)) {
                    value.helpers(&mut helpers);
                    if *prop == PropId::Value && settling_text && node == delivery_node {
                        // The input door repairs its own element when this callback returns.
                        js.push_str(&format!("n{node}.model=String({});", value.js()));
                    } else if *prop == PropId::Value {
                        js.push_str(&format!(
                            "{{const v=String({});if(n{node}.model!==v)controlPublish(n{node},v,false);}}",
                            value.js()
                        ));
                    } else if *prop == PropId::ImageSource {
                        js.push_str(&format!(
                            "if(n{node}.getAttribute('src')!=={})n{node}.setAttribute('src',$image({}));",
                            value.js(),value.js()
                        ));
                    } else if matches!(prop, PropId::Src | PropId::AccessibilityInvalid) {
                        let crate::projection::props::Disposition::Attribute(name, _, _) =
                            crate::projection::props::disposition(*prop)
                        else {
                            unreachable!("src and aria-invalid are attributes");
                        };
                        let text = format!("String({})", value.js());
                        js.push_str(&format!(
                            "{{const value={text};if(n{node}.getAttribute('{name}')!==value)n{node}.setAttribute('{name}',value);}}"
                        ));
                    } else if compact_form {
                        js.push_str(&format!(
                            "{{const text={};if(n{node}.firstChild.data!==text)n{node}.firstChild.data=text;}}",
                            value.js()
                        ));
                    } else {
                        if input {
                            js.push_str(&format!("if(n{node}.firstChild.data!=={})", value.js()));
                        }
                        js.push_str(&format!("n{node}.firstChild.data={};", value.js()));
                    }
                    for id in plan.node(NodesId(*node)).bindings.iter() {
                        let binding = plan.binding(id);
                        if binding.kind == BindingKind::Prop && binding.id == *prop as u16 {
                            census.record(format!("binding {}", id.0), "script");
                        }
                    }
                }
            }
            js.push_str(if extended { "}});" } else { "};" });
            if cold.press && single.is_none() && handler.event == EventKind::Press {
                js.push_str(&format!("acts.set(n{node},n{node}.onclick);"));
            }
            if cold.submit && handler.event == EventKind::Submit {
                js.push_str(&format!("acts.set(n{node},n{node}._submitRun);"));
            }
            if control_node && handler.event == EventKind::Change {
                js.push_str(&format!(
                    "n{node}.onchange=e=>controlRun(n{node},e,n{node}._change);"
                ));
            }
            census.record(key, "script");
        }
        if let Some(hooks) = &control_hooks {
            let early = hooks.activates_early();
            for (node, literal) in &self.controls {
                js.push_str(&format!("n{node}._control=2;"));
                if self.handlers.iter().any(|((site, _), handler)| {
                    site == node && written_control(site, handler.event)
                }) {
                    js.push_str(&format!("controlEditor(n{node});"));
                }
                let init = if let Some(value) = self.bindings.get(&(*node, PropId::Value)) {
                    for id in plan.node(NodesId(*node)).bindings.iter() {
                        let binding = plan.binding(id);
                        if binding.kind == BindingKind::Prop && binding.id == PropId::Value as u16 {
                            census.record(format!("binding {}", id.0), "script");
                        }
                    }
                    value.helpers(&mut helpers);
                    Some(format!("String({})", value.js()))
                } else {
                    literal.as_deref().map(crate::resource::quote)
                };
                if early {
                    let value = init.as_deref().unwrap_or("undefined");
                    if hooks.ordinary {
                        js.push_str(&format!("controlEarly.push([n{node},{value},false]);"));
                    } else {
                        crate::control::admission::writer();
                        if hooks.text_node.is_some() {
                            js.push_str(&format!("n{node}.model={value};"));
                        } else if hooks.input_text() {
                            js.push_str(&format!("controlAdopt(n{node},{value});"));
                        } else {
                            js.push_str(&format!("controlAdopt(n{node},{value},false);"));
                        }
                    }
                } else if let Some(value) = init {
                    js.push_str(&format!("controlPublish(n{node},{value},false);"));
                }
            }
            if let Some(node) = hooks.text_node {
                js.push_str(&format!("textSync(n{node},true);"));
            } else if early && !hooks.presses {
                js.push_str("controlActivate();");
            }
        }
        if census.development && crate::resource::guarded(plan, None) {
            js.push_str("r.exact={verdict:'Accepted',deliveries:[],work:[],cancelled:[]};");
        }
        if let Some(node) = single {
            js.push_str(&crate::control::drain_button(
                &format!("n{node}"),
                &format!("n{node}.onclick"),
            ));
        } else if cold.actions() {
            js.push_str("drain();");
        }
        js.push_str("})();</script>");
        Ok(crate::expr::SCRIPT_START.to_string()
            + &helpers.definitions(census.development, false)?
            + &js)
    }
}

pub(crate) fn walk(
    plan: &Plan,
    pending: Vec<exact_plan::Code>,
) -> Vec<exact_plan::bytecode::Instruction> {
    let mut result = vec![];
    visit(plan, pending, |i, _| result.push(i));
    result
}

// Roots share a worklist so a derive or resource input is decoded only once.
fn visit(
    plan: &Plan,
    mut pending: Vec<exact_plan::Code>,
    mut emit: impl FnMut(exact_plan::bytecode::Instruction, &mut Vec<exact_plan::Code>),
) {
    use exact_plan::{Opcode, Operand};
    let mut seen = BTreeSet::new();
    while let Some(code) = pending.pop() {
        if !seen.insert((code.offset, code.len)) {
            continue;
        }
        for i in exact_plan::bytecode::instructions(plan.code(code)).map(Result::unwrap) {
            if i.op == Opcode::LoadDerive {
                pending.push(plan.derives[i.args[0] as usize].body);
            }
            for (operand, id) in i.op.operands().iter().zip(i.args) {
                if matches!(operand, Operand::Idx("resources")) {
                    pending.extend(resource_inputs(plan, &plan.resources[id as usize]));
                }
            }
            emit(i, &mut pending);
        }
    }
}
pub(crate) fn access(
    plan: &Plan,
    code: exact_plan::Code,
    wanted: exact_plan::Opcode,
) -> BTreeSet<u32> {
    let mut ids = BTreeSet::new();
    visit(plan, vec![code], |i, _| {
        if i.op == wanted {
            ids.insert(i.args[0] as u32);
        }
    });
    ids
}
pub(crate) fn handler_codes<'a>(
    plan: &'a Plan,
    handler: &exact_plan::HandlersRow,
) -> impl Iterator<Item = exact_plan::Code> + 'a {
    std::iter::once(plan.action(handler.action).body)
        .chain(handler.args.iter().map(move |id| plan.arg(id).expr))
}
pub(crate) fn reached(plan: &Plan) -> Vec<u32> {
    let mut reached = writable(plan).clone();
    reached.extend(plan.mutations.iter().map(|m| m.slot.0));
    let mut codes = plan
        .view_bindings()
        .filter(|b| !crate::projection::props::inert_binding(b))
        .map(|b| b.expr)
        .collect::<Vec<_>>();
    codes.extend(plan.regions.iter().flat_map(|r| [r.subject, r.key]));
    codes.extend(plan.facts.replies.actions().map(|id| plan.action(id).body));
    codes.extend(
        plan.component_uses
            .iter()
            .flat_map(|u| u.args.iter().map(|a| plan.arg(a).expr)),
    );
    codes.extend(plan.component_use_actions.iter().flat_map(|ua| {
        std::iter::once(plan.action(ua.target).body)
            .chain(ua.curried.iter().map(|a| plan.arg(a).expr))
    }));
    reached.extend(
        plan.component_def_frames
            .iter()
            .flat_map(|df| df.slots.iter().map(|s| s.0)),
    );
    codes.extend(
        plan.view_nodes()
            .flat_map(|(_, n)| crate::drawing::codes(plan, &n)),
    );
    codes.extend(
        plan.derives
            .iter()
            .filter(|d| d.owner.is_none())
            .map(|d| d.body),
    );
    for r in &plan.resources {
        codes.extend(resource_inputs(plan, r));
    }
    codes.extend(plan.view_handlers().flat_map(|h| handler_codes(plan, &h)));
    reached.extend(
        plan.timers
            .iter()
            .flat_map(|t| access(plan, plan.action(t.action).body, Opcode::StoreSlot)),
    );
    codes.extend(
        plan.timers
            .iter()
            .flat_map(|t| [t.gate, t.key, plan.action(t.action).body]),
    );
    codes.extend(plan.route_guards.iter().map(|g| g.predicate));
    // Follow initializers only for reached slots. A slot already seeded by a
    // write, mutation or component frame still needs its initializer visited.
    codes.extend(reached.iter().map(|&id| plan.slots[id as usize].init));
    visit(plan, codes, |i, pending| {
        if i.op == Opcode::LoadSlot {
            let id = i.args[0] as u32;
            if reached.insert(id) {
                pending.push(plan.slots[id as usize].init);
            }
        }
    });
    reached
        .into_iter()
        .filter(|id| plan.router != Some(exact_plan::SlotsId(*id)))
        .collect()
}
pub(crate) fn resource_inputs<'a>(
    plan: &'a Plan,
    r: &'a exact_plan::ResourcesRow,
) -> impl Iterator<Item = exact_plan::Code> + 'a {
    let pages = plan
        .resource_pages
        .iter()
        .find(|row| plan.resource(row.resource).name == r.name);
    r.args
        .iter()
        .chain(r.gate.iter())
        .chain(r.each.iter())
        .map(|id| plan.arg(id).expr)
        .chain(
            pages
                .into_iter()
                .flat_map(|row| [row.query_key_expr, row.next_expr]),
        )
}
pub(crate) fn writable<'a>(plan: &'a Plan) -> &'a BTreeSet<u32> {
    plan.facts.writable.get_or_init(|| written(plan))
}
fn written(plan: &Plan) -> BTreeSet<u32> {
    plan.view_handlers()
        .map(|h| h.action)
        .chain(plan.component_use_actions.iter().map(|ua| ua.target))
        .chain(plan.facts.replies.actions())
        .flat_map(|action| {
            access(
                plan,
                plan.action(action).body,
                exact_plan::Opcode::StoreSlot,
            )
        })
        .collect()
}
pub(crate) fn depends(plan: &Plan, code: exact_plan::Code) -> bool {
    !access(plan, code, exact_plan::Opcode::LoadSlot).is_disjoint(writable(plan))
}
pub(crate) fn changing_regions(plan: &Plan) -> bool {
    plan.regions.iter().any(|region| {
        plan.baked_path(region.parent, region.arm)
            && [region.subject, region.key].into_iter().any(|code| {
                access(plan, code, Opcode::LoadSlot).into_iter().any(|id| {
                    plan.router != Some(exact_plan::SlotsId(id))
                        && !crate::bindings::fixed_slot(plan, id)
                })
            })
    })
}
pub(crate) fn reads_state(plan: &Plan, code: exact_plan::Code) -> bool {
    access(plan, code, exact_plan::Opcode::LoadSlot)
        .into_iter()
        .any(|id| plan.router != Some(exact_plan::SlotsId(id)))
}

#[cfg(test)]
#[path = "../tests/support/standalone-generated.rs"]
mod generated;
