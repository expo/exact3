//! Browser commands validate their declared target before a turn commits.
use crate::plan::Plan;
use crate::projection::props::{self, idref};
use exact_plan::{Code, Opcode};
use std::{cell::Cell, rc::Rc};

const ROWS: &[(&str, &str)] = &[("showModal", "dialog"), ("close", "dialog")];
/// The dialog transaction's helper, in order. A part marked `true` is the popover stack: it
/// records each auto and hint popover as it opens, saves the open ones before the turn's first
/// `showModal()` hides them, and reopens them when the turn is refused. Only a page that can hold
/// an open popover (`popovers`) ships it.
const HELPER: [(bool, &str); 11] = [
    (false, "let dialogCommands=[],dialogBusy=0;"),
    (true, "const pStack=new Map();document.addEventListener('beforetoggle',e=>{const t=e.target;if(t?.popover&&t.popover!=='manual'){pStack.delete(t);if(e.newState==='open'){pStack.set(t,e.source??null);queueMicrotask(()=>{if(!t.isConnected||!t.matches(':popover-open'))pStack.delete(t);});}}},true);"),
    (false, "function prepareDialogs(o"),
    (true, ",p"),
    (false, "){const list=dialogCommands.splice(0).map(id=>{const e=[...r.querySelectorAll('[id]')].find(e=>e.id===id);if(!e||typeof e.showModal!=='function')throw Error('showModal target '+id+' needs a live dialog');return e;});for(const e of list)if(!e.matches(':modal')){"),
    (true, "if(!o.length&&globalThis.CSS?.supports?.('selector(:popover-open)')){const seen=new Set();for(const [q,s]of [...pStack])if(!q.isConnected||!q.matches(':popover-open'))pStack.delete(q);else if(q.popover!=='manual'){seen.add(q);p.push([q,s]);}for(const q of document.querySelectorAll('[popover]:popover-open'))if(q.popover!=='manual'&&!seen.has(q))p.push([q,undefined]);}"),
    (false, "const w=e.open;if(!w)o.push(e);e.showModal();}}function reconcileDialogs(o){const e=[...o].reverse().find(d=>d?.open);if(!e)return;if(e.hasAttribute('autofocus')){if(document.activeElement!==e)try{e.focus({preventScroll:true});}catch{}if(document.activeElement===e)return;}const ok=c=>{const x=c.closest('[inert]');return !x||!e.contains(x);};const seq=[...e.querySelectorAll(':is(input:not([type=hidden]),button,select,textarea,a[href],area[href],iframe,audio[controls],video[controls],summary,[contenteditable]:not([contenteditable=\"false\"]),[tabindex]):not(:disabled)')].filter(c=>{const ti=c.getAttribute('tabindex');return ti===null||!(parseInt(ti,10)<0);});for(const c of [...e.querySelectorAll('[autofocus]:not(:disabled)'),...seq]){if(!ok(c))continue;if(document.activeElement===c)return;try{c.focus({preventScroll:true});}catch{}if(document.activeElement===c)return;}if(document.activeElement!==e)try{e.focus({preventScroll:true});}catch{}}function closeDialogs(o){for(let i=o.length;i--;)if(o[i].open)try{o[i].close();}catch{}}function restoreDialogs(f"),
    (true, ",p"),
    (false, "){"),
    (true, "p.sort((a,b)=>(a[0].popover==='hint')-(b[0].popover==='hint'));let prev=null;for(const [q,s]of p)try{if(q.isConnected&&!q.matches(':popover-open')){if(s===null)q.showPopover();else if(s?.isConnected)q.showPopover({source:s});else if(prev?.isConnected)q.showPopover({source:prev});else q.showPopover();}if(q.isConnected&&q.matches(':popover-open')&&q.popover!=='hint')prev=q;}catch{}"),
    (false, "if(f?.isConnected&&document.activeElement!==f)try{f.focus({preventScroll:true});}catch{}}"),
];

#[derive(Default)]
pub(crate) struct Selection {
    browser: bool,
    dialog: bool,
    close_dialog: bool,
    defer_dialog: bool,
    pub(crate) focus: bool,
    select_text: bool,
    reveal: bool,
    seek: bool,
    geometry: bool,
    range: bool,
    popover: bool,
    pub(crate) context: bool,
    element_command: bool,
    field_command: bool,
    outbound: bool,
    blur: bool,
    event_commands: bool,
    module_command: bool,
    pub(crate) scheme: bool,
    pub(crate) root_font: bool,
    pub window: bool,
    pub(crate) open_window: bool,
    /// True only when a synchronous user-input handler reaches a command requiring
    /// transient user activation (e.g. `openWindow` / `focus`), which a held,
    /// asynchronously replayed click under `data_split` cannot satisfy (`LLP 1243.001` D4).
    activation_gated_handler: bool,
    pub(crate) post_message: bool,
    pub(crate) game_message: bool,
}

pub(crate) fn enabled(plan: &Plan) -> bool {
    let selection = selected(plan);
    selection.browser || selection.scheme
}
pub(crate) fn browser(plan: &Plan) -> bool {
    selected(plan).browser
}
/// Whether a synchronous handler reaches an activation-requiring browser command
/// (`openWindow` / `focus`). `showModal` requires no transient user activation under the
/// HTML Living Standard and async reply turns (`mutation.then`) run without user activation.
pub(crate) fn requires_sync_activation(plan: &Plan) -> bool {
    selected(plan).activation_gated_handler
}

#[derive(Clone)]
pub(crate) struct HandlerSite {
    event: exact_plan::EventKind,
    node: usize,
    body: Code,
    captures_row: Rc<Cell<bool>>,
}

pub(crate) fn handler_body(
    plan: &Plan,
    census: &mut crate::census::Census,
    scope: &crate::expr::Scope,
    handler: &exact_plan::HandlersRow,
    node: exact_plan::NodesId,
    site: &str,
) -> (String, bool) {
    let command_scope = browser(plan).then(|| {
        let mut command_scope = if handler.args.len != 0 {
            scope.with_command_args(handler.args)
        } else {
            scope.clone()
        };
        command_scope.command_site = Some(HandlerSite {
            event: handler.event,
            node: node.0 as usize,
            body: plan.action(handler.action).body,
            captures_row: Rc::default(),
        });
        command_scope
    });
    let body = census.action_expression(
        plan,
        handler.action,
        command_scope.as_ref().unwrap_or(scope),
        site,
    );
    let captures_row = command_scope
        .and_then(|scope| scope.command_site)
        .is_some_and(|site| site.captures_row.get());
    (body, captures_row)
}

fn command_roots(plan: &Plan) -> Vec<Code> {
    if plan.facts.cold_region.is_some() {
        crate::regions::codes(plan)
    } else {
        plan.view_handlers()
            .map(|h| plan.action(h.action).body)
            .chain(
                plan.component_use_actions
                    .iter()
                    .map(|ua| plan.action(ua.target).body),
            )
            .chain(
                plan.mutations
                    .iter()
                    .filter_map(|m| m.then.map(|a| plan.action(a).body)),
            )
            .chain(plan.timers.iter().map(|t| plan.action(t.action).body))
            .chain(plan.facts.replies.actions().map(|id| plan.action(id).body))
            .collect()
    }
}

pub(crate) fn reaches_command(plan: &Plan, name: &str) -> bool {
    reached(plan, command_roots(plan)).any(|op| op == name)
}

pub(crate) fn selected<'a>(plan: &'a Plan) -> &'a Selection {
    plan.facts.commands.get_or_init(|| {
        let mut seen = Selection {
            // Defer when a handler can navigate and open a dialog in the same turn.
            // A separate navigation button must not disable dialog rollback.
            defer_dialog: plan
                .view_handlers()
                .any(|h| h.event == exact_plan::EventKind::Close)
                || plan.router.is_some_and(|router| {
                    command_roots(plan).into_iter().any(|body| {
                        reached(plan, vec![body]).any(|op| op == "showModal")
                            && crate::active::access(plan, body, Opcode::StoreSlot)
                                .contains(&router.0)
                    })
                }),
            ..Default::default()
        };
        seen.context = plan.view_bindings().any(|b| {
            b.kind == exact_plan::BindingKind::Prop
                && b.id == exact_kernel_style::PropId::ContextPopover as u16
        });
        seen.focus = seen.context || plan.facts.mounted_refs;
        seen.browser = seen.focus;
        for instruction in crate::active::walk(plan, command_roots(plan)) {
            if instruction.op == Opcode::Command
                && instruction.args[1] == 7
                && plan.str(exact_plan::StrId(instruction.args[0] as u32)) == "scrollIntoView"
            {
                seen.seek = true;
            }
            if instruction.op == Opcode::Call {
                use exact_plan::Stdlib;
                match Stdlib::from_wire(instruction.args[0] as u8) {
                    Some(Stdlib::Frame | Stdlib::Measure) => seen.geometry = true,
                    Some(Stdlib::RangeFrame) => seen.range = true,
                    Some(Stdlib::QuerySelectorAll) => {
                        seen.browser = true;
                        continue;
                    }
                    _ => continue,
                }
                seen.focus = true;
                seen.browser = true;
            }
            if instruction.op != Opcode::Command {
                continue;
            }
            let name = plan.str(exact_plan::StrId(instruction.args[0] as u32));
            match name {
                "setMode" => seen.window = true,
                "setScheme" => seen.scheme = true,
                "openWindow" => seen.open_window = true,
                "postMessage" if plan.facts.worlds.enabled() => seen.post_message = true,
                "sendGameMessage" => seen.game_message = true,
                _ if plan.facts.modules.has_command(name) => {
                    seen.module_command = true;
                    seen.browser = true;
                }
                _ => {
                    seen.browser = true;
                    seen.popover |= matches!(name, "showPopover" | "hidePopover" | "togglePopover");
                    seen.module_command |= name == "saveFile";
                    seen.element_command |=
                        matches!(name, "scrollBy" | "setSelectionRange" | "showPicker");
                    seen.outbound |= matches!(name, "openURL" | "share");
                    seen.field_command |= matches!(name, "format" | "setRangeText");
                    seen.focus |= seen.popover || seen.element_command || seen.field_command;
                    seen.dialog |=
                        !plan.facts.mounted_refs && matches!(name, "showModal" | "close");
                    seen.close_dialog |= name == "close";
                    seen.focus |= matches!(name, "focus" | "selectText" | "scrollIntoView");
                    seen.reveal |= name == "scrollIntoView";
                    seen.select_text |= name == "selectText";
                    seen.blur |= name == "blur";
                    seen.root_font |= name == "setRootFontSize";
                    seen.event_commands |= matches!(name, "preventDefault" | "stopPropagation");
                }
            }
        }
        let sync_handler_codes: Vec<Code> = plan
            .view_handlers()
            .filter(|h| {
                matches!(
                    h.event,
                    exact_plan::EventKind::Press | exact_plan::EventKind::Submit
                )
            })
            .map(|h| plan.action(h.action).body)
            .chain(
                plan.component_use_actions
                    .iter()
                    .map(|ua| plan.action(ua.target).body),
            )
            .collect();
        seen.activation_gated_handler = reached(plan, sync_handler_codes).any(|name| {
            !matches!(
                name,
                "setMode"
                    | "setScheme"
                    | "setRootFontSize"
                    | "showModal"
                    | "close"
                    | "blur"
                    | "scrollIntoView"
            )
        });
        seen
    })
}
fn reached<'a>(plan: &'a Plan, codes: Vec<Code>) -> impl Iterator<Item = &'a str> {
    crate::active::walk(plan, codes)
        .into_iter()
        .filter(|i| i.op == Opcode::Command)
        .map(|i| plan.str(exact_plan::StrId(i.args[0] as u32)))
}
pub(crate) fn handles_key(plan: &Plan, handler: &exact_plan::HandlersRow) -> bool {
    crate::events::keyboard(handler.event)
        && (crate::events::key_record(plan, handler)
            || reached(plan, vec![plan.action(handler.action).body])
                .any(|name| matches!(name, "preventDefault" | "stopPropagation")))
}

pub(crate) fn dialog_command(plan: &Plan, i: &exact_plan::bytecode::Instruction) -> bool {
    !plan.facts.mounted_refs
        && i.op == Opcode::Command
        && matches!(
            plan.str(exact_plan::StrId(i.args[0] as u32)),
            "showModal" | "close"
        )
}

pub(crate) fn prove_row_ids(plan: &Plan) {
    if !selected(plan).dialog {
        return;
    }
    let mut proof = Plan::new(plan);
    proof.idref_sources = plan.idref_sources;
    for (site, node) in plan.view_nodes() {
        if node.handlers.len == 0 || !idref::repeated_site(plan, site) {
            continue;
        }
        let mut scope = idref::site_scope(plan, node.parent, node.arm);
        scope.turns = true;
        for id in node.handlers.iter() {
            let handler = plan.handler(id);
            let body = plan.action(handler.action).body;
            if !body_shows_dialog(plan, body) {
                continue;
            }
            let mut scope = scope.with_command_args(handler.args);
            let captures_row = Rc::new(Cell::new(false));
            scope.command_site = Some(HandlerSite {
                event: handler.event,
                node: site,
                body,
                captures_row: captures_row.clone(),
            });
            let _ = crate::expr::collect_with_sites(&proof, body, &scope);
            if captures_row.get() {
                plan.facts.dialog_row_handlers.borrow_mut().insert(id.0);
            }
        }
    }
    plan.facts
        .dialog_row_ids
        .replace(proof.facts.dialog_row_ids.into_inner());
    if let Some(copies) = proof.facts.dialog_copies.into_inner() {
        plan.facts.dialog_copies.get_or_init(|| copies);
    }
}

fn body_shows_dialog(plan: &Plan, body: Code) -> bool {
    exact_plan::bytecode::instructions(plan.code(body))
        .flatten()
        .any(|i| dialog_command(plan, &i))
}

fn can_remove_dialog(plan: &Plan, body: Code, dialog: usize) -> bool {
    let writes = crate::active::access(plan, body, Opcode::StoreSlot);
    if writes.is_empty() {
        return false;
    }
    let inputs = idref::arms(plan, dialog)
        .into_iter()
        .flat_map(|arm| {
            let region = plan.region(plan.arm(arm).region);
            [region.subject, region.key]
        })
        .collect();
    crate::active::walk(plan, inputs)
        .iter()
        .any(|op| op.op == Opcode::LoadSlot && writes.contains(&(op.args[0] as u32)))
}

pub(crate) fn lower(
    plan: &Plan,
    name: &str,
    args: &[String],
    handler: Option<&HandlerSite>,
) -> Result<String, String> {
    if name == "setScheme" {
        let [value] = args else {
            return Err("setScheme needs light, dark or system".into());
        };
        return Ok(format!("chooseScheme({value});"));
    }
    if name == "setMode" {
        let [axis, value] = args else {
            return Err("setMode needs an axis and a value".into());
        };
        return Ok(crate::window_mode::setter(plan, axis, value));
    }
    if name == "openWindow" {
        return match args {
            [url] => Ok(format!("routeOpenWindow({url});")),
            [url, reuse] => Ok(format!("routeOpenWindow({url},{reuse});")),
            _ => Err("openWindow needs a url and optional reuse flag".into()),
        };
    }
    if name == "sendGameMessage" {
        return crate::world::send(plan, args);
    }
    if name == "postMessage" && plan.facts.worlds.enabled() {
        let [text, target] = args else {
            return Err("postMessage needs a command string and a surface target".into());
        };
        return Ok(format!(
            "browserCommands.push([worldPost,{text},{target}]);"
        ));
    }
    if let Some(call) = plan.facts.modules.command(plan, name, args)? {
        return Ok(format!("browserCommands.push([moduleCommand,[{call}]]);"));
    }
    // Timer and mutation continuations can run outside any mounted row.
    let key = if handler.is_some() {
        "k"
    } else {
        "typeof k==='string'?k:null"
    };
    let target_command = |apply: &str| {
        format!(
            "browserCommands.push([{apply},['{name}',{}],{key}]);",
            args.join(",")
        )
    };
    match (name, args) {
        ("openURL", [url]) => {
            return Ok(format!(
                "browserCommands.push([outbound,['openURL',null,null,{url}]]);"
            ))
        }
        ("share", [title, text, url, files]) if files == "null" => {
            return Ok(format!(
                "browserCommands.push([outbound,['share',{title},{text},{url}]]);"
            ))
        }
        ("share", _) => return Err("Web share accepts title, text and url. Remove files.".into()),
        ("copyText", _) => {
            return Err("`copyText(value)` needs the `clipboard.write` grant in app.json.".into())
        }
        ("preventDefault" | "stopPropagation", [])
            if handler.is_some_and(|site| {
                use exact_plan::EventKind as E;
                crate::events::keyboard(site.event)
                    || matches!(
                        site.event,
                        E::Contextmenu | E::Press | E::Pointerdown | E::Pointerup | E::Pointermove
                    )
            }) =>
        {
            return Ok(format!("browserCommands.push([()=>e.{name}()]);"));
        }
        ("preventDefault", [])
            if handler.is_some_and(|site| {
                matches!(
                    site.event,
                    exact_plan::EventKind::Wheel | exact_plan::EventKind::Cancel
                )
            }) =>
        {
            return Ok("browserCommands.push([()=>e.preventDefault()]);".into());
        }
        ("showPopover" | "togglePopover", [_, _]) | ("hidePopover", [_]) => {
            return Ok(target_command("popoverCommand"));
        }
        ("showModal" | "close", [_]) if plan.facts.mounted_refs => {
            return Ok(target_command("mountedDialog"));
        }
        ("saveFile", [_, path, file])
            if plan.facts.modules.file_picker || plan.facts.app_module.has_owned_sources() =>
        {
            return Ok(format!(
                "browserCommands.push([moduleCommand,['app','saveFile',[{path},{file}]]]);"
            ));
        }
        ("format", [_, _] | [_, _, _])
        | ("setRangeText", [_, _] | [_, _, _, _] | [_, _, _, _, _]) => {
            return Ok(target_command("fieldCommand"));
        }
        ("showPicker", [_])
        | ("scrollBy", [_, _, _])
        | ("setSelectionRange", [_, _, _] | [_, _, _, _]) => {
            return Ok(target_command("elementCommand"));
        }
        ("scrollIntoView", [_, _, _, _, _, row, _]) if row == "null" => {
            return Ok(format!(
                "browserCommands.push([seekByKey,[{}],{key}]);",
                args.join(",")
            ));
        }
        ("scrollIntoView", [id, block, inline, behavior]) => {
            if let Ok(target) = serde_json::from_str::<String>(id) {
                crate::focus::validate(plan, handler.map(|site| site.node), &target, name)?;
            }
            return Ok(format!(
                "browserCommands.push([revealById,[{id},{block},{inline},{behavior}],{key}]);"
            ));
        }
        ("focus" | "selectText", [id]) => {
            if let Ok(target) = serde_json::from_str::<String>(id) {
                crate::focus::validate(plan, handler.map(|site| site.node), &target, name)?;
            }
            return Ok(format!("browserCommands.push([{name}ById,{id},{key}]);"));
        }
        ("setRootFontSize", [value]) => {
            return Ok(format!("browserCommands.push([setRootFontSize,{value}]);"));
        }
        ("blur", []) => return Ok("browserCommands.push([blurActive]);".into()),
        ("blur", [id]) => return Ok(format!("browserCommands.push([blurActive,{id}]);")),
        ("focus" | "selectText", _) => {
            return Err(format!("browser Command {name} needs one element id"))
        }
        ("blur", _) => return Err("browser Command blur takes at most one element id".into()),
        _ => {}
    }
    let Some((_, tag)) = ROWS.iter().find(|(command, _)| *command == name) else {
        return Err(format!("browser Command {name} needs its declared web lowering; use a supported browser command"));
    };
    let [argument] = args else {
        return Err(format!("browser Command {name} needs one target id"));
    };
    let target: String = serde_json::from_str(argument)
        .map_err(|_| format!("browser Command {name} needs a constant target id. Pass a literal id or a component prop that expands to one."))?;
    let dialog = idref::command_target(plan, handler.map(|site| site.node), &target, tag, name)?;
    let apply = if name == "close" {
        "closeBrowserDialog"
    } else {
        "openBrowserDialog"
    };
    if dialog.scoped {
        let handler = handler.ok_or_else(|| {
            format!("browser Command {name} in a dialog copy needs its own handler")
        })?;
        if can_remove_dialog(plan, handler.body, dialog.site) {
            let operation = if name == "close" {
                "closing"
            } else {
                "opening"
            };
            return Err(format!("browser Command {name} target {target:?} may be removed by this handler. Keep its arm and row unchanged while {operation} it."));
        }
        plan.facts.scoped_dialog.set(true);
        let id = if idref::repeated_site(plan, dialog.site) {
            handler.captures_row.set(true);
            plan.facts
                .dialog_row_ids
                .borrow_mut()
                .insert(dialog.site, target.clone());
            idref::instance_id(plan, dialog.site, &target)
        } else {
            argument.clone()
        };
        return Ok(format!("browserCommands.push([{apply},{id},true]);"));
    }
    plan.facts.unscoped_dialog.set(true);
    Ok(if selected(plan).ordered() {
        format!("browserCommands.push([{apply},{argument}]);")
    } else {
        format!("dialogCommands.push({argument});")
    })
}

/// An authored context handler stops propagation. Open its menu after its turn
/// commits, using the target the turn may have just mounted.
pub(crate) fn menu_turn(plan: &Plan, event: exact_plan::EventKind, turn: String) -> String {
    if event == exact_plan::EventKind::Contextmenu && selected(plan).context {
        format!("if({turn}==='Accepted')contextPopover(e)")
    } else {
        turn
    }
}

impl Selection {
    fn ordered(&self) -> bool {
        self.focus
            || self.blur
            || self.outbound
            || self.event_commands
            || self.post_message
            || self.game_message
            || self.module_command
            || self.root_font
            || self.close_dialog
            || self.dialog && self.defer_dialog
    }
}

pub(crate) fn share_dialog_copies(plan: &Plan, authored: Option<&Plan>) -> Result<(), String> {
    if let Some(authored) = authored.filter(|_| selected(plan).dialog) {
        idref::share_dialog_copies(plan, authored)?;
        plan.facts
            .dialog_row_ids
            .replace(authored.facts.dialog_row_ids.borrow().clone());
        plan.facts
            .dialog_row_handlers
            .replace(authored.facts.dialog_row_handlers.borrow().clone());
    }
    Ok(())
}

pub(crate) fn turn_template(plan: &Plan, template: &str, popovers: bool) -> Result<String, String> {
    let selection = selected(plan);
    // Focus can dispatch actions synchronously while opening or restoring a dialog.
    // Hold those actions until the turn accepts, and discard them on rollback.
    let hooks = match (selection.dialog, transactional(plan)) {
        (true, false) => ["", "", "prepareBrowserDialogs();", "", "", "", ""].map(String::from),
        (true, true) => TRANSACTION.map(|parts| stack(parts, popovers)),
        (false, _) => Default::default(),
    };
    let mut template = template.to_owned();
    for (marker, code) in TURN_MARKERS.into_iter().zip(hooks) {
        template = crate::active::events::replace_once(&template, marker, &code)?;
    }
    Ok(template)
}

/// The dialog transaction's turn hooks, one per marker in `TURN_MARKERS`. A part marked `true`
/// carries the popover stack's list.
const TRANSACTION: [&[(bool, &str)]; 7] = [
    &[(false, "if(dialogBusy){dialogBusy.push(body);return;}")],
    &[
        (false, "const _dc=dialogCommands,_d=[]"),
        (true, ",_po=[]"),
        (false, ";dialogCommands=[];let _df;"),
    ],
    &[
        (false, "if(dialogCommands.length){const _dp=prepared;_df=document.activeElement;dialogBusy=[];try{prepareDialogs(_d"),
        (true, ",_po"),
        (false, ");}finally{prepared=_dp;}}"),
    ],
    &[(false, "if(_d.length)try{reconcileDialogs(_d);}catch{}")],
    &[
        (false, "_d.length=0;"),
        (true, "_po.length=0;"),
        (false, "_df=null;dialogCommands=_dc;const due=dialogBusy;dialogBusy=0;if(due)for(const body of due)queueMicrotask(()=>turn(body));"),
    ],
    &[(false, "try{if(_d.length){dialogBusy=[];try{closeDialogs(_d);}catch{}}")],
    &[
        (false, "}finally{if(_d.length){try{restoreDialogs(_df"),
        (true, ",_po"),
        (false, ");}catch{}_d.length=0;"),
        (true, "_po.length=0;"),
        (false, "}_df=null;dialogBusy=0;dialogCommands=_dc;}"),
    ],
];

/// The parts of the dialog transaction a page ships: the popover stack's only with `popovers`.
fn stack(parts: &[(bool, &str)], popovers: bool) -> String {
    parts
        .iter()
        .filter(|(stack, _)| popovers || !stack)
        .map(|(_, part)| *part)
        .collect()
}

/// Whether the page can hold an open popover when its dialog opens: a node with a `popover`
/// (a menu, an invoker's target, a dialog shown as a popover), or a fragment, whose host
/// document's own popovers `showModal()` hides.
pub(crate) fn popovers(authored: &Plan, fragment: bool) -> bool {
    fragment
        || (0..authored.nodes.len())
            .any(|site| props::has_prop(authored, site, exact_kernel_style::PropId::Popover))
}

const TURN_MARKERS: [&str; 7] = [
    "/*turn.command-entry*/",
    "/*turn.command-begin*/",
    "/*turn.commands*/",
    "/*turn.effects*/",
    "/*turn.commit*/",
    "/*turn.rollback*/",
    "/*turn.abort*/",
];

/// Whether the page's dialogs take the turn's transaction rather than the ordered command queue.
pub(crate) fn transactional(plan: &Plan) -> bool {
    let selection = selected(plan);
    selection.dialog && !(selection.ordered() || plan.facts.scoped_dialog.get())
}

pub(crate) fn wire(
    plan: &Plan,
    mut runtime: String,
    development: bool,
    popovers: bool,
    data_module: bool,
) -> Result<String, String> {
    let selection = selected(plan);
    let scoped = plan.facts.scoped_dialog.get();
    if selection.dialog && plan.facts.cold_region.is_some() {
        return Err("browser Command showModal needs the live dialog transaction".into());
    }
    let mut script = String::new();
    if selection.dialog {
        if scoped || selection.ordered() {
            let dialog = crate::routes::select_template(
                include_str!("focus-dialog.js"),
                "close-dialog",
                selection.close_dialog,
            );
            script.push_str(&crate::routes::select_template(
                &dialog,
                "scoped-dialog",
                scoped,
            ));
            if scoped
                && !selection.ordered()
                && (plan.facts.unscoped_dialog.get()
                    || plan
                        .timers
                        .iter()
                        .any(|timer| body_shows_dialog(plan, plan.action(timer.action).body)))
            {
                script.push_str("const dialogCommands={push(id){browserCommands.push([openBrowserDialog,id]);}};");
            }
        } else {
            script.push_str(&stack(&HELPER, popovers));
        }
    }
    if selection.focus {
        script.push_str(&crate::focus::runtime(
            development,
            selection.select_text,
            selection.reveal,
            selection.geometry,
            selection.popover
                || selection.context
                || selection.element_command
                || selection.range
                || selection.field_command,
            plan.facts.mounted_refs,
        )?);
        if plan.facts.mounted_refs {
            script.push_str(include_str!("mounted-references.js"));
        }
        if selection.seek {
            script.push_str("const seekByKey=(()=>{");
            script.push_str(include_str!("list-window-item.js"));
            script.push_str(include_str!("reveal-row.js"));
            script.push_str("return seek;})();\n");
        }
        if selection.popover || selection.context {
            script.push_str(&crate::routes::select_template(
                include_str!("popover.js"),
                "context",
                selection.context,
            ));
        }
        if selection.range {
            script.push_str(include_str!("range-frame.js"));
        }
        if selection.field_command {
            script.push_str(include_str!("field-command.js"));
        }
        if selection.element_command {
            script.push_str("function elementCommand([method,id,...args],key){focusById(id,key,node=>{if(method==='showPicker'){if(node.type==='file')node.value='';node.showPicker?.()}else if(method==='scrollBy'||node.selectionStart!=null)node[method](...args)})}");
        }
    }
    if popovers
        && plan
            .view_bindings()
            .any(|b| crate::events::dataset_mentions(plan, &b, "ui-focus-cycle"))
    {
        script.push_str(include_str!("popover-tab.js"));
    }
    if selection.outbound {
        script.push_str(include_str!("outbound.js"));
    }
    if plan.facts.route_options.client_shell
        && plan
            .view_handlers()
            .any(|h| crate::events::keyboard(h.event))
    {
        script.push_str(include_str!("route-keys.js"));
    }
    if selection.root_font {
        script.push_str(include_str!("root-font.js"));
    }
    if selection.blur {
        script.push_str(include_str!("blur-target.js"));
    }
    if scoped || selection.ordered() {
        // The route splitter wraps a stable turn declaration to retry a missing view.
        if data_module {
            runtime = module_turn(&runtime)?;
        }
        script.push_str(&crate::routes::select_template(
            include_str!("focus-turn.js"),
            "module",
            data_module,
        ));
    }
    script.push_str(&runtime);
    // A reply or a landing that arrives while a dialog turn is open waits for it whole, so
    // recovery branches and delivery logs still read the turn's synchronous verdict.
    if transactional(plan) {
        for (from, to) in [
            (
                "function complete(capability,reply){",
                "function complete(capability,reply){if(dialogBusy){queueMicrotask(()=>complete(capability,reply));return 'Queued';}",
            ),
            (
                "function deliver(capability,reply){",
                "function deliver(capability,reply){if(dialogBusy){queueMicrotask(()=>deliver(capability,reply));return 'Queued';}",
            ),
            (
                "function land(){",
                "function land(){if(dialogBusy){queueMicrotask(land);return 'Queued';}",
            ),
        ] {
            if script.contains(from) {
                script = crate::active::events::replace_once(&script, from, to)?;
            }
        }
    }
    Ok(script)
}

fn module_turn(runtime: &str) -> Result<String, String> {
    crate::active::events::replace_once(
        runtime,
        "function turn(body",
        "function commitBrowserTurn(body",
    )
}

#[derive(Clone)]
pub(crate) struct SchemeCookie {
    pub name: String,
    pub path: Option<String>,
}

pub(crate) fn scheme_path(plan: &Plan) -> Result<Option<String>, String> {
    let mut patterns = plan
        .routes
        .iter()
        .filter(|row| !row.notfound)
        .map(|row| plan.str(row.pattern).split('/').skip(1));
    let Some(first) = patterns.next() else {
        return Ok(None);
    };
    let mut prefix = first
        .take_while(|segment| !segment.is_empty() && !segment.starts_with(':'))
        .collect::<Vec<_>>();
    for pattern in patterns {
        let shared = prefix
            .iter()
            .copied()
            .zip(pattern)
            .take_while(|(left, right)| left == right)
            .count();
        prefix.truncate(shared);
    }
    let path = exact_route::canonical(&format!("/{}", prefix.join("/")));
    if path.contains(';') {
        return Err("setScheme needs an app base path without a cookie attribute delimiter".into());
    }
    Ok(Some(path))
}

pub(crate) fn scheme_head(cookie: Option<&SchemeCookie>) -> String {
    cookie.map_or_else(String::new, |cookie| {
        let name = crate::sanitize::escape_inline_script(&cookie.name);
        format!(
            "<style>html{{color-scheme:light dark}}</style><script>(()=>{{try{{const v=document.cookie.match(/(?:^|; ){name}=(light|dark|system)(?:;|$)/)?.[1];if(v&&v!=='system')document.documentElement.style.colorScheme=v;}}catch(error){{console.error('Cannot read the kept scheme',error);}}}})();</script>"
        )
    })
}

pub(crate) fn scheme_turn(
    plan: &Plan,
    mut template: String,
    cookie: Option<&SchemeCookie>,
) -> Result<String, String> {
    let enabled = selected(plan).scheme;
    let cold = plan.facts.cold_region.is_some();
    if cold && enabled {
        template = crate::active::events::replace_once(
            &template,
            "/*scheme.release*/return verdict='Accepted';",
            "verdict='Accepted';/*scheme.release*/return verdict;",
        )?;
    }
    for (marker, code) in [
        (
            "/*scheme.begin*/",
            "const previousScheme=schemeNext;schemeNext=undefined;",
        ),
        ("/*scheme.release*/", "releaseScheme(previousScheme);"),
        ("/*scheme.abort*/", "schemeNext=previousScheme;"),
    ] {
        template = crate::active::events::replace_once(
            &template,
            marker,
            if enabled { code } else { "" },
        )?;
    }
    if !enabled {
        return Ok(template);
    }
    let cookie = cookie.ok_or("setScheme needs the app's document and its scheme cookie")?;
    let key = crate::resource::quote(&format!("{}=", cookie.name));
    let path = cookie.path.as_deref().map_or_else(
        || r"(location.pathname.replace(/(?:\/index\.html|\/)$/,'')||'/')".into(),
        crate::resource::quote,
    );
    Ok(format!(
        "const schemeCookie={key},schemePath={path};{}{template}",
        include_str!("scheme.js")
    ))
}

#[cfg(test)]
#[path = "dialog_popover_tests.rs"]
mod popover_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seeded_module_commands_need_one_turn_and_keep_the_retry_argument() {
        let turn = "function turn(body,retry){return retry;}";
        assert_eq!(
            module_turn(turn).unwrap(),
            "function commitBrowserTurn(body,retry){return retry;}"
        );
        assert!(module_turn("").is_err());
        assert!(module_turn(&turn.repeat(2)).is_err());
    }

    #[test]
    fn seeded_dialog_command_hooks_refuse_missing_and_duplicate_anchors() {
        let plan=contract::compile("component App\n  action reveal\n    showModal(\"confirm\")\n  view\n    button press=reveal\n      text \"Reveal\"\n").unwrap();
        let plan = crate::plan::Plan::new(&plan);
        let runtime = include_str!("mutation.js");
        let template = turn_template(&plan, runtime, true).unwrap();
        let wired = wire(&plan, template, false, true, false).unwrap();
        assert!(wired.contains("queueMicrotask(()=>complete(capability,reply))"));
        assert!(wired.contains("queueMicrotask(()=>deliver(capability,reply))"));
        assert!(wired.contains("queueMicrotask(land)"));
        let turn_body = &wired[wired.find("function turn(body)").expect("turn body")..];
        let close_pos = turn_body
            .find("closeDialogs(_d)")
            .expect("closeDialogs hook");
        let put_back_pos = turn_body.find("putBack(saved)").expect("putBack call");
        let restore_pos = turn_body
            .find("restoreDialogs(_df,_po)")
            .expect("restoreDialogs hook");
        let busy_clear_pos = turn_body[restore_pos..]
            .find("dialogBusy=0")
            .map(|o| restore_pos + o)
            .expect("dialogBusy clear after restoreDialogs");
        assert!(
            close_pos < put_back_pos && put_back_pos < restore_pos && restore_pos < busy_clear_pos,
            "closeDialogs must run before DOM rollback and restoreDialogs after DOM rollback before clearing dialogBusy"
        );
        for from in TURN_MARKERS {
            for changed in [
                runtime.replace(from, ""),
                runtime.replace(from, &from.repeat(2)),
            ] {
                assert!(turn_template(&plan, &changed, true)
                    .unwrap_err()
                    .contains(from));
            }
        }
    }
    #[test]
    fn dialog_command_helper_stays_under_its_byte_row() {
        fn compressed(source: &str) -> usize {
            let mut output = Vec::new();
            {
                let mut w = brotli::CompressorWriter::new(&mut output, 4096, 11, 22);
                std::io::Write::write_all(&mut w, source.as_bytes()).unwrap();
            }
            output.len()
        }
        let limits: toml::Value = crate::recorded::ratchets();
        let accepts = |source: &str| {
            source.len() <= limits["browser_commands"]["raw"].as_integer().unwrap() as usize
                && compressed(source)
                    <= limits["browser_commands"]["brotli"].as_integer().unwrap() as usize
        };
        // The helper with its popover stack is the largest a page ships.
        let helper = stack(&HELPER, true);
        println!(
            "browser command helper: raw={} Brotli={}",
            helper.len(),
            compressed(&helper)
        );
        assert!(accepts(&helper));
        let seed = format!(
            "{helper}{}",
            "x".repeat(
                limits["browser_commands"]["raw"].as_integer().unwrap() as usize + 1 - helper.len()
            )
        );
        assert!(!accepts(&seed));
    }
    mod acceptance {
        use crate as exact_static_web;
        include!("../tests/dialog_commands.rs");
        include!("../tests/modal_derive.rs");
    }
}
