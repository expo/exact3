//! Publication of control reads and writes (LLP 1172.011.000, LLP 1191 S2).
use crate::control_emission::{owned, parts, RowHooks};
use crate::plan::Plan;
use crate::projection::{
    nodes::{bound_value, managed_text, needs_control, reads_control, textarea},
    props,
};
use exact_kernel::{NodeType, PropId};
use exact_plan::{
    EventKind::{Change, Input, Press},
    Opcode, RegionKind,
};
use std::{collections::BTreeSet, path::Path};

/// A page the session opens cold runs no first turn, so nothing is delivered:
/// each adopted control takes the published value as its model, and a later
/// repair writes that instead of nothing.
pub(crate) const COLD_MODELS: &str = "for(const [n,v]of controlEarly)n.model=v;controlEarly=null;";

pub(crate) fn textarea_markup(html: &mut String, value: Option<&str>) {
    if let Some(value) = value {
        // The parser consumes one initial line feed after the opening tag.
        if value.starts_with(['\n', '\r']) {
            html.push('\n');
        }
        html.push_str(&crate::projection::escape(value));
    }
}

pub(crate) fn retain_focus(plan: &Plan) -> &'static str {
    let selected = plan.nodes.iter().enumerate().any(|(site, node)| {
        let Some(binding) = props::binding(plan, site, PropId::RetainFocus) else {
            return false;
        };
        let mut selection = Plan::new(plan);
        selection
            .facts
            .route_arms
            .clone_from(&plan.facts.route_arms);
        let scope = props::site_scope(&selection, node.parent, node.arm);
        crate::focus::reachable(&selection, site)
            && crate::expr::constant(&selection, binding.expr, &scope)
                != Some(exact_plan::Value::Bool(false))
    });
    if selected {
        concat!(
            "<script>(()=>{",
            include_str!("control/retain-focus.js"),
            "})();</script>"
        )
    } else {
        ""
    }
}

#[derive(Default, serde::Serialize)]
pub(crate) struct Needs {
    controls: Vec<(usize, Vec<&'static str>)>,
    pub(crate) union: BTreeSet<&'static str>,
}

impl Needs {
    pub(crate) fn readonly_sites(&self) -> impl Iterator<Item = usize> + '_ {
        self.controls
            .iter()
            .filter_map(|(site, parts)| parts.contains(&"readonly").then_some(*site))
    }
}

pub(crate) fn readonly_diagnostic(
    site: usize,
    map: &contract::SourceMap,
    app: &Path,
) -> exact_diag::Diagnostic {
    let id = exact_diag::Id {
        name: "web.control-readonly",
        class: exact_diag::Class::Finding,
        severity: exact_diag::Severity::Warning,
        title: "An unread text field is readonly",
    };
    let mut finding = exact_diag::Diagnostic::new(id, "This bound text field defaults to readonly. To allow edits, add a reader or set readonly=false.");
    finding.range = crate::provenance::range(map, site, app).ok();
    finding
}

fn editable(plan: &Plan, site: usize) -> bool {
    props::binding(plan, site, PropId::Editable).is_some_and(|binding| {
        crate::expr::lower(plan, binding.expr, &Default::default()).as_deref() != Ok("false")
    })
}

/// Model parts selected by each managed control and their per-document union.
pub(crate) fn needs(plan: &Plan) -> Needs {
    let turns = crate::projection::nodes::turns(plan);
    let mut needs = Needs::default();
    for (site, node) in plan.nodes.iter().enumerate() {
        if !crate::regions::included(plan, node.parent, node.arm) {
            continue;
        }
        let text = node.node_type == NodeType::TextInput as u8;
        let kind = (node.node_type == NodeType::Control as u8)
            .then(|| props::literal(plan, site, PropId::Type))
            .flatten();
        let discrete = matches!(
            kind.as_deref(),
            Some("checkbox" | "range" | "select" | "switch")
        );
        if !text && !discrete {
            continue;
        }
        let bound = bound_value(plan, &node);
        let reader = reads_control(plan, &node);
        let mut events = node.handlers.iter().map(|id| plan.handler(id).event);
        let change = events.any(|event| event == Change);
        #[rustfmt::skip]
        let parts: Vec<_> = [
            ("cancel", change && matches!(kind.as_deref(), Some("range" | "select"))),
            ("composition", text && (reader || bound && editable(plan, site)) && turns),
            ("early", reader),
            ("hold", text && reader && turns),
            ("offer", change),
            ("readonly", readonly(plan, site, &node)),
            ("settle", !node.handlers.is_empty()),
            ("unread", bound && discrete && !reader),
            ("writer", bound && turns),
        ].into_iter().filter_map(|(name, selected)| selected.then_some(name)).collect();
        if !parts.is_empty() {
            needs.union.extend(parts.iter().copied());
            needs.controls.push((site, parts));
        }
    }
    needs
}

pub(crate) fn row_kind(plan: &Plan, site: usize, node: &exact_plan::NodesRow) -> u8 {
    if needs_control(plan, site, node) {
        return 1;
    }
    2 * u8::from(managed_text(plan, node))
}

pub(crate) fn readonly(plan: &Plan, site: usize, node: &exact_plan::NodesRow) -> bool {
    node.node_type == NodeType::TextInput as u8
        && bound_value(plan, node)
        && !reads_control(plan, node)
        && !props::has_prop(plan, site, PropId::Editable)
        && (crate::projection::nodes::controlled(plan)
            || crate::list_window::contains_node(plan, node))
}

#[derive(Default)]
pub(crate) struct Hooks {
    selected: bool,
    retired_events: bool,
    unread: bool,
    range: bool,
    range_reader: bool,
    range_cancel: bool,
    select: bool,
    text: bool,
    text_rows: bool,
    textarea: bool,
    textarea_writer: bool,
    unbound_text: bool,
    routed: bool,
    editable: bool,
    checked: bool,
    pub(crate) change: bool,
    readers: bool,
    click: bool,
    general_events: bool,
    select_change: bool,
    select_default: bool,
    input: bool,
    development: bool,
}

pub(crate) fn activate(plan: &Plan, page: &mut crate::projection::Page) -> Result<(), String> {
    if let Some(hooks) = &page.control_hooks {
        let activation = hooks.activation(plan)?;
        page.shift_activation_view(activation.len());
        page.activation
            .insert_str(crate::expr::SCRIPT_START.len(), &activation);
    } else if crate::projection::nodes::controlled(plan) {
        return Err("Controlled inputs need a row writer; restore the control hooks".into());
    }
    Ok(())
}

fn refreshes_editor_rows(plan: &Plan) -> bool {
    if plan.router.is_none() || plan.resources.is_empty() {
        return false;
    }
    let refreshed = crate::active::walk(
        plan,
        plan.actions.iter().map(|action| action.body).collect(),
    )
    .into_iter()
    .filter_map(|op| (op.op == Opcode::Refresh).then_some(op.args[0] as u32))
    .collect::<BTreeSet<_>>();
    !refreshed.is_empty()
        && plan.view_nodes().any(|(site, node)| {
            if row_kind(plan, site, &node) != 2
                || !reads_control(plan, &node)
                || !crate::regions::included(plan, node.parent, node.arm)
            {
                return false;
            }
            let mut arm = node.arm;
            while let Some(owner) = arm {
                let region = plan.region(plan.arm(owner).region);
                if region.kind == RegionKind::Each
                    && !crate::active::access(plan, region.subject, Opcode::LoadResource)
                        .is_disjoint(&refreshed)
                {
                    return true;
                }
                arm = region.arm;
            }
            false
        })
}

impl Hooks {
    pub(crate) fn for_plan(plan: &Plan, retired_events: bool) -> Self {
        let mut hooks = Self {
            selected: crate::projection::nodes::controlled(plan),
            retired_events,
            development: plan.facts.development,
            routed: plan.router.is_some(),
            ..Self::default()
        };
        for (site, node) in plan.view_nodes() {
            if !crate::regions::included(plan, node.parent, node.arm) {
                continue;
            }
            let textarea = textarea(plan, &node);
            hooks.textarea |= textarea;
            let kind = row_kind(plan, site, &node);
            hooks.textarea_writer |= textarea && kind == 2 && bound_value(plan, &node);
            if kind == 0 {
                continue;
            }
            let events = || node.handlers.iter().map(|id| plan.handler(id).event);
            let change = events().any(|event| event == Change);
            let input = events().any(|event| event == Input);
            let reads = input || change;
            hooks.change |= change;
            hooks.input |= input;
            hooks.readers |= !node.handlers.is_empty();
            hooks.general_events |= events().any(|event| kind == 1 || event != Input);
            if kind == 2 {
                hooks.text_rows = true;
                hooks.unbound_text |= !props::has_prop(plan, site, PropId::Value);
                hooks.text |= reads;
                hooks.editable |= !reads && bound_value(plan, &node) && editable(plan, site);
                continue;
            }
            hooks.unread |= !reads;
            hooks.click |= reads && events().any(|event| event == Press);
            match props::literal(plan, site, PropId::Type).as_deref() {
                Some("checkbox" | "switch") => hooks.checked = true,
                Some("range") => {
                    hooks.range = true;
                    hooks.range_reader |= reads;
                    hooks.range_cancel |= change;
                }
                Some("select") => {
                    hooks.select = true;
                    hooks.select_change |= change;
                    hooks.select_default |= !props::has_prop(plan, site, PropId::Value);
                }
                _ => {}
            }
        }
        hooks
    }

    pub(crate) fn event_dispatch(&self) -> Option<bool> {
        self.selected
            .then(|| self.readers && !self.text_reader_only())
    }

    /// Whether startup emits the read-first pre-activation scan & delivery (`D1`, `D11`, `D12`, `C14`).
    pub(crate) fn activates_early(&self) -> bool {
        self.selected && self.text
    }

    fn text_reader_only(&self) -> bool {
        self.text
            && !self.general_events
            && !self.checked
            && !self.range
            && !self.select
            && !self.editable
    }

    pub(crate) fn activation(&self, plan: &Plan) -> Result<String, String> {
        if !self.selected {
            return Ok(String::new());
        }
        let values = self.text_rows || self.range;
        #[rustfmt::skip]
        let select = pick(self.select, if self.checked || values { "if(n.localName==='select'){controlSelect(n,write);return}" } else { "controlSelect(n,write);" });
        #[rustfmt::skip]
        let work = pick(self.development, "$work.controlVisits=($work.controlVisits||0)+1;");
        let text_only = self.text_reader_only();
        let restore = self.input || self.change;
        let text_offer = self.text && self.change;
        let hold = self.activates_early();
        let source_editor = hold && refreshes_editor_rows(plan);
        #[rustfmt::skip]
        let postpone = if hold {
            "if(n.composing||n._hold){if(write)n._owed=true;return}"
        } else if text_offer || self.editable {
            "if(n.composing){if(write)n._owed=true;return}"
        } else {
            pick(self.text || self.editable, "if(n.composing)return;")
        };
        let click = pick(self.click, "if(n._click)return;");
        let range = pick(self.range, "if(n.type==='range')n._painted=n.value;");
        let record = pick(self.range, "n._painted=value;");
        let clear_owed = pick(hold || text_offer || self.editable, "n._owed=false;");
        let invalidate = pick(self.range, "n._painted=undefined;");
        #[rustfmt::skip]
        let checked = pick(self.checked, "if(n.type==='checkbox'){if(write||n.checked!==n.model){n.checked=n.model;n._shown=null;}return}");
        let shown = pick(!text_only, "n._shown=null;");
        let bound = pick(self.unbound_text, "n.model!==undefined&&");
        let write_value = if self.textarea_writer {
            "if(n.localName==='textarea')writeTextarea(n,n.model);else n.value=n.model;"
        } else {
            "n.value=n.model;"
        };
        let paint = if text_only {
            if self.textarea_writer {
                format!("if({bound}(write||n.value!==n.model)){{{write_value}}}")
            } else {
                format!("if({bound}(write||n.value!==n.model))n.value=n.model;")
            }
        } else if values {
            format!("if({bound}(write||n.value!==(n._painted??n.model))){{{write_value}{range}{shown}}}")
        } else {
            String::new()
        };
        #[rustfmt::skip]
        let supersede = pick(self.text && self.change, "if(n._control===2&&n._offer&&n._reading===undefined&&!n.composing&&!n._hold)controlRetire(n);");
        // A new text input gets its initial native value from the row's attributes.
        let force = if source_editor && text_only && !self.textarea {
            "n._control!==undefined"
        } else {
            "true"
        };
        let writer = format!(
            "function controlRepair(n,write=false){{{postpone}{click}{select}{checked}{paint}}}\
             function controlPublish(n,value,shape){{{work}n.model=value;{supersede}if(n._reading===value&&!shape){{{clear_owed}{record}return}}{invalidate}controlRepair(n,{force});}}"
        );
        let offer = pick(self.change, "function controlOffer(n,p){n._offer=p;if(p)controlOffers.add(n);else controlOffers.delete(n);}function controlRetire(n){if(n._offer){n._ended=n._edit;controlOffer(n,null);}}");
        let retire = pick(self.change, "controlRetire(n);");
        let end = if !text_only {
            format!("function controlEnd(n){{{retire}controlRepair(n);}}")
        } else {
            String::new()
        };
        let lone = if text_offer {
            "if(input&&n._control===2&&!n._input&&n._change&&document.activeElement!==n){controlOffer(n,null);const edit=n._edit,out=controlRun(n,{type:'change',stopPropagation(){}},n._change,p);n._ended=edit;queueMicrotask(()=>{if(n._ended===edit)n._ended=undefined;});return out;}"
        } else {
            ""
        };
        let hold_in_run = if hold {
            "if(n._hold&&!e._early){if(e.isComposing){n.composing=true;n._hold=false;}else{n._hold=false;if(e.type==='change')n._owed=false;}}"
        } else {
            ""
        };
        #[rustfmt::skip]
        let events = self.readers.then(|| compact_parts(include_str!("control/events.js"), &[
                ("retire", &format!("{offer}{end}")),
                ("argument", if restore { ",run,snapshot" } else { pick(!text_only, ",run") }),
                ("live", "if(n._retired)return 'Dropped';"),
                ("door", if text_only { "if(!n.isConnected||!r.contains(n))return 'Dropped';if(n.matches(':disabled,[inert],[inert] *'))return controlRepair(n),'Dropped';" } else { "if(!n._control)return run(e);if(!r.isConnected||!r.contains(n))return 'Dropped';if(n.matches(':disabled')||n.closest('[inert]'))return controlEnd(n),'Dropped';" }),
                ("checked", pick(self.checked, "n.type==='checkbox'?{checked:n.checked}:")),
                ("bounds", pick(self.range, ",step:n.step,min:n.min,max:n.max")),
                ("input", &format!("{hold_in_run}{}", if text_only { "" } else if self.text { "const input=e.type==='input'||e.type==='compositionend';" } else { "const input=e.type==='input';" })),
                ("payload", if text_only { "const p=snapshot??controlRead(n);" } else if self.change {
                    "const change=e.type==='change';if(change&&n._ended!==undefined&&n._ended===n._edit){if(n._cancel!==n._edit)controlRepair(n);return 'Dropped'}const p=input||change?snapshot??(n._offer&&change?n._offer:controlRead(n)):null;"
                } else if restore { "const p=input?(snapshot??controlRead(n)):null;" } else { "const p=input?controlRead(n):null;" }),
                ("compose", if text_only { "if(n.composing){if(n._heard===p.value)return;n._heard=p.value;}" } else { pick(self.text, "if(input&&n.composing){if(n._heard===p.value)return;n._heard=p.value;}") }),
                ("edit", pick(self.change || self.click, "if(input)n._edit=(n._edit||0)+1;")),
                ("lone", lone),
                ("offer", if text_only { "" } else if self.change { include_str!("control/offer.js") } else { "n._shown=p;" }),
                ("click-start", pick(self.click, "const click=e.type==='click'&&n._reader,edit=n._edit;n._click=click;")),
                ("reading", if text_only { "p.value" } else { "p===n._shown?p?.checked??p?.value:undefined" }),
                ("deliver", if text_only { "return n._input?.({target:p,stopPropagation:()=>e.stopPropagation()})" } else { "return run?.call(n,p?{target:p,stopPropagation:()=>e.stopPropagation()}:e)" }),
                ("click-end", pick(self.click, "n._click=false;if(click)setTimeout(()=>{if(r.contains(n)&&edit===n._edit)controlRepair(n)},0);else ")),
                ("pending", pick(self.change, "&&!(n._offer&&!run)")),
        ])).transpose()?.unwrap_or_default();
        #[rustfmt::skip]
        let choices = self.select.then(|| compact_parts(include_str!("select.js"), &[
                ("default", pick(self.select_default, "if(!o.disabled&&!c.has())c.set(undefined,i);")),
                ("disabled", pick(self.select_default, "n.disabled&&n.model===undefined?0:")),
                ("shown", shown),
        ])).transpose()?.unwrap_or_default();
        let reader = pick(self.editable, "if(!n._input&&!n._change)return;");
        let editor_input = if self.text {
            format!("n.onbeforeinput=()=>{{n._ending=false;}};n.oninput=e=>{{{reader}if(typeof n._ending==='string'){{const end=n._ending;n._ending=false;if(n.value===end)return}}return controlRun(n,e,n._input);}};")
        } else {
            String::new()
        };
        let prior = pick(text_offer, "n._before=n.value;n._prior=n._offer;");
        let clear_prior = pick(text_offer, "n._prior=null;");
        let change_payload = pick(
            text_offer,
            "||n._change&&!n._input&&value!==n._before&&n._offer?.value!==value",
        );
        let restore_prior = pick(
            text_offer,
            "if(n._change&&!n._input&&value===n._before&&!n._retired&&r.contains(n))controlOffer(n,n._prior);n._prior=null;",
        );
        let commit = if self.text {
            format!("const value=n.value;if(n._input&&n._heard!==value{change_payload})controlRun(n,e,n._input,{{value}});{restore_prior}")
        } else {
            String::new()
        };
        let retire = pick(text_offer, "if(value!==n.model)controlRetire(n);");
        let has_debt = hold || text_offer || self.editable;
        let debt = if has_debt {
            if self.text {
                format!("if(n._owed){{n._owed=false;{retire}controlRepair(n);}}else{{")
            } else {
                format!("if(n._owed){{n._owed=false;{retire}controlRepair(n);}}")
            }
        } else {
            String::new()
        };
        let read = pick(self.editable, "if(n._input||n._change)");
        let awaited = pick(text_offer, "if(!n._offer||n._input)");
        let settle = if self.text {
            if has_debt {
                format!("{read}{awaited}controlRepair(n);}}")
            } else {
                format!("{read}{awaited}controlRepair(n);")
            }
        } else {
            String::new()
        };
        let end_mark = pick(self.text, "n._ending=n.value;");
        let hold_clear = pick(hold, "n._hold=false;");
        let hold_events = if hold {
            let listeners = "n.addEventListener('keyup',e=>{if(!e.isComposing)controlRelease(n);});n.addEventListener('blur',()=>controlRelease(n));";
            if source_editor {
                format!("if(controlEarly){{{listeners}}}")
            } else {
                listeners.into()
            }
        } else {
            String::new()
        };
        let release_retire = pick(
            text_offer,
            "if(n._offer&&n._offer.value!==n.model)controlRetire(n);",
        );
        let hold_helper = if hold {
            format!(
                "function controlRelease(n){{if(!n._hold||n._retired||!r.contains(n))return;n._hold=false;if(n._owed){{n._owed=false;{release_retire}controlRepair(n);}}else {awaited}controlRepair(n);}}"
            )
        } else {
            String::new()
        };
        #[rustfmt::skip]
        let editor = (self.text || self.editable).then(|| compact_parts(include_str!("control/editor.js"), &[
            ("editor-input", &editor_input),
            ("hold-start", hold_clear),
            ("clear-prior", clear_prior),
            ("hold-end", hold_clear),
            ("prior", &format!("{}{prior}", pick(self.text, "n._ending=false;n._heard=undefined;"))),
            ("commit", &commit),
            ("debt", &debt),
            ("settle", &settle),
            ("end-mark", end_mark),
            ("hold-events", &hold_events),
            ("blur", pick(text_offer, "n.addEventListener('focus',controlNextEdit);n.addEventListener('blur',()=>{if(n._retired||!r.contains(n))return;if(n._offer){controlRetire(n);controlRepair(n);}});")),
        ])).transpose()?.unwrap_or_default();
        let early_activate = if hold {
            let run_input = pick(
                self.input,
                "if(in_)controlRun(n,{type:'input',_early:true,stopPropagation(){}},n._input,p);",
            );
            let run_change = pick(
                self.change,
                "if(ch)controlRun(n,{type:'change',_early:true,stopPropagation(){}},n._change,p);",
            );
            let hold_offer = pick(
                text_offer,
                "else if(n._change){n._edit=(n._edit||0)+1;p.edit=n._edit;controlOffer(n,p);}",
            );
            let bound_val = pick(self.unbound_text, "value!==undefined&&");
            let discrete = pick(
                self.checked || self.range || self.select,
                "if(n._control!==2){controlPublish(n,value,shape);continue;}",
            );
            let editable_guard = pick(
                self.editable,
                "if(!n._input&&!n._change&&!n.readOnly)continue;",
            );
            format!(
                "let controlEarly=[];\
                 function controlActivate(){{\
                   const items=controlEarly;controlEarly=null;if(!items?.length)return;\
                   const active=document.activeElement,reads=items.map(([n,v,s])=>[n,v,s,controlRead(n)]),deliveries=[];let last;\
                   for(const [n,value,shape,p]of reads){{\
                     {discrete}\
                     n.model=value;const cur=p.value,cold=n.defaultValue;\
                     if(cur===cold){{if({bound_val}cur!==value)controlRepair(n,true);continue;}}\
                     {editable_guard}\
                     if(!n._input&&!n._change){{if({bound_val}cur!==value)controlRepair(n,true);continue;}}\
                     if(n===active){{n._hold=true;if(cur!==value){{if(n._input)last=[n,true,false,p];{hold_offer}}}continue;}}\
                     if(cur===value)continue;\
                     deliveries.push([n,!!n._input,!!n._change,p]);\
                   }}\
                   if(last)deliveries.push(last);\
                   for(const [n,in_,ch,p]of deliveries){{{run_input}{run_change}}}\
                 }}"
            )
        } else {
            String::new()
        };
        #[rustfmt::skip]
        let script = [
            pick(self.range_reader, include_str!("range-number.js")),
            pick(self.textarea_writer, include_str!("control/textarea.js")),
            &choices,
            &editor,
            &hold_helper,
            pick(self.range_cancel || self.text && self.change, "function controlNextEdit(){this._edit=(this._edit||0)+1;this._cancel=undefined;}"),
            pick(self.range_cancel || self.select_change, include_str!("control/gesture.js")),
            &writer, &events, &early_activate,
        ].concat();
        Ok(owned(&script).into_owned())
    }

    pub(crate) fn retire(&self) -> &'static str {
        pick(
            self.unread,
            "r.removeEventListener('input',controlObserve,true);",
        )
    }

    pub(crate) fn restores_at_startup(&self) -> bool {
        self.input || self.change
    }

    #[rustfmt::skip]
    pub(crate) fn bootstrap(&self, startup: bool) -> Result<String, String> {
        let unread = pick(self.unread, "const controlObserve=e=>{const n=e.target;if(n._control===1&&!n._reader)controlRepair(n)};r.addEventListener('input',controlObserve,true);");
        let restore = self.input || self.change;
        let select = pick(self.select, "n.localName==='select'?n.options[n._choices?.get(n.model)??0]?.value:");
        let range = pick(self.range, "n._painted??");
        let bound = pick(self.unbound_text, "if(n._control===2&&n.model===undefined)continue;");
        let early = startup && restore;
        let observation = if early {
            "const p=snapshots?snapshots.get(n):controlRead(n);if(!p)continue;"
        } else {
            "const p=controlRead(n);"
        };
        let read = if restore {
            format!("if(n._input||n._change){{{bound}{observation}if((p.checked??p.value)!==({select}{range}n.model)){{const item=[n,p];if(n===active)last=item;else pending.push(item);}}continue;}}")
        } else {
            String::new()
        };
        let deliver = if restore {
            let input = pick(
                self.input,
                "if(n._input)controlRun(n,{type:'input',stopPropagation(){}},n._input,p);",
            );
            let change = pick(
                self.change,
                "if(n._change)controlRun(n,{type:'change',stopPropagation(){}},n._change,p);",
            );
            format!("if(last)pending.push(last);for(const [n,p] of pending){{{input}{change}}}")
        } else {
            String::new()
        };
        let restored = self.selected.then(|| compact_parts(include_str!("control-snapshot.js"), &[
            ("snapshot-open", if early {
                "let controlRestored;function controlSnapshot(e){"
            } else { "addEventListener('pageshow',e=>{" }),
            ("snapshot-event", if early { "e?.persisted" } else { "e.persisted" }),
            ("snapshot-start", &format!("{}{}", pick(early,
                "if(adoption){controlRestored=new Map();return;}const snapshots=controlRestored;controlRestored=undefined;"),
                pick(restore,"const active=document.activeElement,pending=[];let last;"))),
            ("snapshot-close", if early { "}addEventListener('pageshow',controlSnapshot);" } else { "});" }),
            ("snapshot-read", &read),
            ("snapshot-targets", if self.textarea { "input,select,textarea" } else { "input,select" }),
            ("snapshot-deliver", &deliver),
        ])).transpose()?.unwrap_or_default();
        let freeze_work = pick(self.development, "$work.controlFreezeVisits=($work.controlFreezeVisits||0)+1;");
        let shared = pick(self.routed, "r._controlOffers??=");
        let kept = if self.change {
            format!("const controlOffers={shared}new Set();addEventListener('pagehide',e=>{{if(!hidden&&e.persisted)for(const n of controlOffers){{{freeze_work}controlEnd(n);}}}});")
        } else {
            String::new()
        };
        Ok(owned(&format!("{unread}{restored}{kept}")).into_owned())
    }

    #[rustfmt::skip]
    pub(crate) fn rows(&self, retire: &str, conditional: bool) -> RowHooks {
        let retire = format!("{}{retire}", pick(self.selected, "controlDrop(node);"));
        let mut hooks = RowHooks { retire, retired_events: self.retired_events, control_dispatch: self.event_dispatch(), ..RowHooks::default() };
        let textarea = pick(self.textarea, "if(name==='value'&&row.tag==='textarea'){if(fresh)node.defaultValue=value;continue;}");
        if !self.selected {
            hooks.attrs.insert_str(0, textarea);
            return hooks;
        }
        hooks.press = if hooks.control_dispatch == Some(true) { "controlRun(node,e,e=>node._press(e))" } else { "node._press(e)" };
        hooks.click = "if(!row.control||row.event?.[0]==='click')";
        // Leave the focused subtree in place. Later rows can move around it.
        hooks.stable_focus = self.text_rows && conditional && !self.routed;

        let choices = pick(self.select, "if(node.localName==='select'&&node._options!==row.children){node._options=row.children;node._choices=null;node._bounds=true;}");
        let shape = if self.select || self.range { "node._bounds" } else { "false" };
        let select = pick(self.select, "node.localName==='select'?row.attrs.value:");
        let checked = pick(self.checked, "node.type==='checkbox'?row.attrs.checked!=null:");
        let value = format!("{select}{checked}String(row.attrs.value??'')");
        let value = if self.textarea {
            format!("node.localName==='textarea'?String(row.attrs.value??'').replace(/\\r\\n?/g,'\\n'):{value}")
        } else {
            value
        };
        let listen = pick(self.readers || self.editable, "controlListen(node,row);");
        let clear_bounds = pick(self.range || self.select, "node._bounds=false;");
        let bound = pick(self.unbound_text, "(row.control===1||row.attrs.value!==undefined)&&");
        let early_branch = if self.activates_early() {
            let early_val = if self.unbound_text {
                "row.control===2&&row.attrs.value===undefined?undefined:value"
            } else {
                "value"
            };
            format!("if(controlEarly&&!fresh){{node._control=row.control;{listen}controlEarly.push([node,{early_val},{shape}]);}}else{{")
        } else {
            String::new()
        };
        let early_close = pick(self.activates_early(), "}");
        let record = if self.select && !self.checked && !self.range && !self.text_rows {
            format!("if(row.control){{const shape=node._options!==row.children;if(shape){{node._options=row.children;node._choices=null;}}const value=row.attrs.value;if(node.model!==value||shape)controlPublish(node,value,shape);node._control=row.control;{listen}}}")
        } else {
            format!("if(row.control){{{choices}const value={value};{early_branch}if({bound}(node.model!==value||{shape}))controlPublish(node,value,{shape});node._control=row.control;{listen}{early_close}{clear_bounds}}}")
        };
        let disabled = pick(self.change, "if(name==='disabled'&&value!==null&&!node.disabled&&node._offer)controlEnd(node);");
        let bounds = pick(self.range, "if(node.type==='range'&&(name==='min'||name==='max'||name==='step')&&node.getAttribute(name)!==String(value))node._bounds=true;");
        let enable = pick(self.select_default, "if(name==='disabled'&&node.localName==='select'&&node.disabled===(value===null))node._options=null;");
        let checked = pick(self.checked, "||name==='checked'");
        let value_attr = if self.text_reader_only() { "!fresh&&name==='value'".into() } else { format!("(name==='value'{checked})&&!fresh") };
        let attrs = format!("{textarea}if(row.control){{if({value_attr})continue;{disabled}{bounds}{enable}}}");
        hooks.attrs = attrs;
        hooks.record = record;

        let editable = pick(self.editable, "if(n._control===2&&!n.readOnly)controlEditor(n);");
        if self.text_reader_only() {
            hooks.listeners.push_str(&format!("function controlListen(n,row){{n._input=row.events?.[0]?.press||row.press;if(n._input)controlEditor(n);{editable}}}"));
        } else if self.readers {
            let editor = pick(self.text, "if(n._control===2)controlEditor(n);else ");
            let gesture = pick(self.range_cancel, "if(n.type==='range'&&n._change){n.onpointerdown=controlNextEdit;n.onpointercancel=()=>controlCancel(n)}");
            let escape = pick(self.select_change, "if(n.localName==='select'&&n._change)n.onkeydown=e=>{if(e.key==='Escape'&&n._offer)controlCancel(n)};");
            let change = pick(self.change, "n._change=events?.find(e=>e.event[0]==='change')?.press||(row.event?.[0]==='change'?row.press:null);if(n._change){n.onchange=e=>controlRun(n,e,n._change);if(n._control===1)n.onblur=()=>{if(n._offer)controlOffer(n,null)};}");
            let input = pick(self.input, "n._input=events?.find(e=>e.event[0]==='input')?.press||(!row.event&&!events||row.event?.[0]==='input'?row.press:null);");
            hooks.listeners.push_str(&format!("function controlListen(n,row){{const events=row.events;{input}{change}n._reader=n._input||n._change;if(n._reader&&!n.oninput){{{editor}n.oninput=e=>controlRun(n,e,n._input);{gesture}{escape}}}{editable}}}"));
        } else if self.editable {
            hooks.listeners.push_str(&format!("function controlListen(n,row){{{editable}}}"));
        }
        let targets = if self.textarea {
            "'input,select,textarea'"
        } else {
            "'input,select'"
        };
        let drop_composing = pick(self.text || self.editable, "c.composing=false;");
        let drop_offer = pick(self.change, "controlOffer(c,null);");
        let drop_prior = pick(self.text && self.change, "c._prior=null;");
        let drop_hold = pick(self.activates_early(), "c._hold=false;");
        let drop_owed = pick(
            self.activates_early() || self.text && self.change || self.editable,
            "c._owed=false;",
        );
        let clear_node = format!(
            "c._retired=true;{drop_composing}{drop_hold}{drop_owed}{drop_prior}{drop_offer}"
        );
        hooks.listeners.push_str(&format!(
            "function controlDrop(n){{for(const c of n._control?[n]:n.firstElementChild?n.querySelectorAll({targets}):[])if(c._control){{{clear_node}}}}}"
        ));
        if self.change && self.routed {
            hooks.listeners.push_str(&format!("function controlInside(n,run){{if(n._offer)run(n);for(const c of n.querySelectorAll({targets}))if(c._offer)run(c);}}"));
        }
        hooks
    }
}

fn compact_parts(template: &str, parts_: &[(&str, &str)]) -> Result<String, String> {
    Ok(parts(template, parts_)?
        .lines()
        .map(str::trim_start)
        .collect())
}

fn pick(needed: bool, script: &'static str) -> &'static str {
    if needed {
        script
    } else {
        ""
    }
}

#[cfg(test)]
#[path = "control_hooks_tests.rs"]
mod tests;
