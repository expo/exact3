//! Admission to ordered early input: a document whose every control and gesture target is
//! plain (LLP 1172.011.000 §9). The verdict is a function of the authored plan alone.
use crate::{active, plan::Plan, projection::props};
use exact_kernel::{NodeType, PropId};
use exact_plan::{ArmsId, BindingKind, Code, EventKind, HandlersRow, NodesId, NodesRow, Opcode};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

#[derive(Deserialize)]
struct Rule<'a> {
    #[serde(borrow)]
    when: Vec<&'a str>,
    class: &'a str,
    #[serde(default)]
    awaited: bool,
    #[serde(borrow, default)]
    clause: Option<&'a str>,
}

#[derive(Clone, Copy, serde::Serialize)]
pub(crate) struct Decision {
    pub class: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub awaited: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clause: Option<&'static str>,
}

/// The terminal's lines for the documents outside admission: the awaited row, the clause
/// that failed and the fix, one line for each clause.
pub(crate) fn notes<'a>(decisions: impl Iterator<Item = (&'a str, &'a Decision)>) -> String {
    let mut rows = BTreeMap::<_, Vec<&str>>::new();
    for (file, decision) in decisions {
        if let (Some(awaited), Some(clause)) = (decision.awaited, decision.clause) {
            rows.entry((decision.class, clause, awaited))
                .or_default()
                .push(file);
        }
    }
    let mut text = String::new();
    for ((class, clause, awaited), files) in rows {
        let (row, fix) = awaited.split_once(": ").unwrap_or((awaited, ""));
        let fix = if clause == WRITER_ABSENT {
            REBUILD
        } else {
            fix
        };
        let more = files.len().saturating_sub(3);
        let named = files[..files.len() - more].join(", ");
        let rest = if more == 0 {
            String::new()
        } else {
            format!(" and {more} more")
        };
        text.push_str(&format!(
            "\nnote: {row} in {named}{rest} ({class}: {clause}): published without ordered early input; {fix}"
        ));
    }
    text
}

pub(crate) struct Admission {
    pub decision: Decision,
    /// Whether the document has a control with state or a reader, or a gesture target.
    pub interactive: bool,
    pub fields: BTreeMap<usize, u32>,
    pub frozen: BTreeMap<usize, u32>,
}

/// The document's one verdict. Every wrapper over the authored plan computes the same
/// verdict, because `classify` reads only the plan; a wrapper over an altered copy of the
/// plan is handed the document's verdict by `hand` before anything reads it.
pub(crate) fn for_plan<'a>(plan: &'a Plan) -> &'a Admission {
    verdict(plan)
}

fn verdict<'a>(plan: &'a Plan) -> &'a Rc<Admission> {
    plan.facts
        .early_input
        .get_or_init(|| Rc::new(classify(plan)))
}

/// Gives a wrapper that publishes part of `document` from an altered plan the document's
/// verdict: a split cold region and the route-lowered wrapper.
pub(crate) fn hand(document: &Plan, wrapper: &Plan) {
    let handed = wrapper.facts.early_input.set(Rc::clone(verdict(document)));
    debug_assert!(handed.is_ok(), "a wrapper classified its own part");
}

/// Whether the publisher gives this document the reference publisher's control bodies and
/// no recorder.
pub(crate) fn outside(plan: &Plan) -> bool {
    for_plan(plan).decision.awaited.is_some()
}

/// A publisher built with `EXACT_CONTROL_WRITER_ABSENT` set is this publisher without the
/// admitted writer: it admits no document, so every page takes the path of a page outside
/// admission, and each entry of the admitted writer refuses to run. A page outside
/// admission pays nothing for the admitted writer exactly when both publishers give it the
/// same bytes; the control sequences hold every such page to that.
const ABSENT: bool = option_env!("EXACT_CONTROL_WRITER_ABSENT").is_some();

/// What such a publisher says of itself: on the first line of its result, as the clause of
/// every document's decision, and where an entry of the admitted writer refuses to run.
const WRITER_ABSENT: &str = "this publisher was built without the admitted control writer";
const REBUILD: &str = "publish with a publisher built without EXACT_CONTROL_WRITER_ABSENT.";

/// The first statement of each entry of the admitted writer: its recorder, its drain and
/// its bodies. No page outside admission reaches one.
pub(crate) fn writer() {
    assert!(!ABSENT, "{WRITER_ABSENT}");
}

/// Whether this publisher was built without the admitted writer, as what it says of itself.
pub(crate) fn absent() -> Option<&'static str> {
    ABSENT.then_some(WRITER_ABSENT)
}

/// Heads a result with what a publisher without the admitted writer says of itself, so no
/// publication from such a build passes for the ordinary publisher's: the first line of the
/// plain output and the result's first key. A refused operation's result stays null.
pub(crate) fn mark(text: &mut String, result: &mut serde_json::Value, absent: Option<&str>) {
    if let Some(absent) = absent {
        text.insert_str(0, &format!("{absent}\n"));
        if !result.is_null() {
            result["admitted_control_writer"] = format!("absent: {absent}").into();
        }
    }
}

/// A rule's decision. A publisher without the admitted writer admits no document and gives
/// every decision that one clause, so every document's note names the build.
fn decide(rule: &Rule<'static>, absent: Option<&'static str>) -> Decision {
    Decision {
        class: rule.class,
        awaited: (rule.awaited || absent.is_some()).then_some(AWAITED),
        clause: absent.or(rule.clause),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Text,
    Choice,
}

/// A text field, one of the four discrete controls, or a control of a kind not recognised.
/// A native button is a gesture target, not a control.
fn control(plan: &Plan, site: usize, node: &NodesRow) -> Option<Option<Kind>> {
    if node.node_type == NodeType::TextInput as u8 {
        return Some(Some(Kind::Text));
    }
    if node.node_type != NodeType::Control as u8 {
        return None;
    }
    match literal_type(plan, site) {
        Some("button") => None,
        Some("checkbox" | "switch" | "range" | "select") => Some(Some(Kind::Choice)),
        _ => Some(None),
    }
}

/// The literal `type` of a native control, read from the plan without lowering: lowering
/// asks for the verdict.
fn literal_type<'a>(plan: &'a Plan, site: usize) -> Option<&'a str> {
    let binding = props::binding(plan, site, PropId::Type)?;
    let mut code = exact_runner::vm::instructions(plan.code(binding.expr));
    let (text, end) = (code.next()?.ok()?, code.next()?.ok()?);
    (text.op == Opcode::Str && end.op == Opcode::Return && code.next().is_none())
        .then(|| plan.str(exact_plan::StrId(text.args[0] as u32)))
}

fn model(plan: &Plan, site: usize) -> Vec<exact_plan::BindingsRow> {
    [PropId::Checked, PropId::Value]
        .into_iter()
        .filter_map(|prop| props::binding(plan, site, prop))
        .filter(|b| !exact_runner::vm::is_literal(plan, plan.code(b.expr)))
        .collect()
}

fn bound_slot(plan: &Plan, site: usize, binding: &exact_plan::BindingsRow) -> Option<u32> {
    if let Some((Opcode::LoadSlot, slot)) = crate::bindings::stops::direct_read(plan, binding.expr)
    {
        return Some(slot);
    }
    // A numeric range binds its HTML value through the scalar string conversion.
    if literal_type(plan, site) != Some("range") {
        return None;
    }
    let code = active::walk(plan, vec![binding.expr]);
    match code.as_slice() {
        [load, cast, ret]
            if load.op == Opcode::LoadSlot
                && cast.op == Opcode::Call
                && cast.args[0] == exact_plan::Stdlib::ToString as u64
                && ret.op == Opcode::Return =>
        {
            Some(load.args[0] as u32)
        }
        _ => None,
    }
}

/// The reader is exactly "store the argument in this slot": one parameter, no authored
/// argument, one write, and a body of the load, the store and the return.
fn stores_argument(plan: &Plan, handler: &HandlersRow, slot: u32) -> bool {
    let action = plan.action(handler.action);
    let code = active::walk(plan, vec![action.body]);
    handler.args.len == 0
        && action.params.len == 1
        && action
            .writes
            .iter()
            .map(|w| plan.write(w).slot.0)
            .eq([slot])
        && matches!(code.as_slice(), [load, store, ret]
            if load.op == Opcode::LoadParam
                && load.args[0] == 0
                && store.op == Opcode::StoreSlot
                && store.args[0] == u64::from(slot)
                && ret.op == Opcode::Return)
}

/// The elements and regions a node sits in, at every depth.
fn enclosing(
    plan: &Plan,
    parent: Option<NodesId>,
    arm: Option<ArmsId>,
) -> (BTreeSet<usize>, BTreeSet<usize>) {
    let (mut nodes, mut regions) = (BTreeSet::new(), BTreeSet::new());
    let mut pending = vec![(parent, arm)];
    while let Some((parent, arm)) = pending.pop() {
        if let Some(id) = parent {
            if nodes.insert(id.0 as usize) {
                pending.push((plan.node_parent(id), plan.node_arm(id)));
            }
        }
        if let Some(id) = arm {
            let rid = plan.arms[id.0 as usize].region;
            if regions.insert(rid.0 as usize) {
                pending.push((plan.region_parent(rid), plan.region_arm(rid)));
            }
        }
    }
    (nodes, regions)
}

/// Every expression a node carries: its attributes, its styles and its drawing arguments.
fn codes(plan: &Plan, node: &NodesRow) -> Vec<(exact_plan::BindingsRow, Code)> {
    let mut codes: Vec<_> = node
        .bindings
        .iter()
        .map(|id| plan.binding(id))
        .map(|b| (b, b.expr))
        .collect();
    if let (Some(surface), Some(first)) = (node.surface, codes.first().copied()) {
        for arg in plan.surfaces[surface.0 as usize].args.iter() {
            codes.push((first.0, plan.surface_args[arg.0 as usize].expr));
        }
    }
    codes
}

fn classify(plan: &Plan) -> Admission {
    let mut facts = BTreeSet::new();
    let routed = plan.router.is_some();
    let reads = |code: Code| active::access(plan, code, Opcode::LoadSlot);
    // Each control: its one binding to state is its value or checked, loading directly a
    // root slot that no other control binds.
    let mut owners = BTreeMap::new();
    let mut controls = BTreeMap::new();
    for (site, node) in plan.nodes.iter().enumerate() {
        let Some(kind) = control(plan, site, &node) else {
            continue;
        };
        let bound = model(plan, site);
        let reads = |event: EventKind| {
            let mut handlers = node.handlers.iter();
            handlers.any(|id| plan.handler(id).event == event)
        };
        let reader = reads(EventKind::Input) || reads(EventKind::Change);
        // An open change offer is retired at a persisted pagehide without delivery, so a
        // text field read only by `change` can lose a draft across a kept history entry.
        if kind == Some(Kind::Text) && reads(EventKind::Change) && !reads(EventKind::Input) {
            facts.insert("change-only");
        }
        if bound.is_empty() && !reader {
            // A literal or unbound control nobody reads holds no state of the app.
            if kind.is_none() && !node.handlers.is_empty() {
                facts.insert("indirect");
            }
            controls.insert(site, None);
            continue;
        }
        if reader {
            facts.insert(if kind == Some(Kind::Text) {
                "text"
            } else {
                "choice"
            });
        }
        let slot = match (kind, bound.as_slice()) {
            (Some(_), [binding]) => bound_slot(plan, site, binding).filter(|slot| {
                let slot = &plan.slots[*slot as usize];
                slot.owner.is_none() && !slot.persist
            }),
            _ => None,
        };
        let Some(slot) = slot else {
            facts.insert("indirect");
            controls.insert(site, None);
            continue;
        };
        let nid = NodesId(site as u32);
        if crate::admission::repeated(plan, plan.node_parent(nid), plan.node_arm(nid)) {
            facts.insert("repeated");
        }
        if owners.insert(slot, site).is_some() {
            facts.insert("shared");
        }
        if !reader {
            // A bound control nobody reads has no reader that stores its argument.
            facts.insert("reader");
        }
        controls.insert(site, Some(slot));
    }
    // Each control's reader stores its argument in the control's slot and does nothing
    // else, and nothing but that reader, on that control, assigns the slot.
    let mut own = BTreeMap::new();
    for (&slot, &site) in &owners {
        for id in plan.node(NodesId(site as u32)).handlers.iter() {
            let handler = plan.handler(id);
            if !matches!(handler.event, EventKind::Input | EventKind::Change) {
                continue;
            }
            if !stores_argument(plan, &handler, slot) {
                facts.insert("reader");
            }
            if own
                .insert(handler.action.0, (slot, site))
                .is_some_and(|other| other != (slot, site))
            {
                facts.insert("foreign");
            }
        }
    }
    for (action, row) in plan.actions.iter().enumerate() {
        let assigned = row.writes.iter().map(|w| plan.write(w).slot.0);
        let reader = own.get(&(action as u32));
        if assigned
            .filter(|slot| owners.contains_key(slot))
            .any(|slot| reader.is_none_or(|(own, _)| *own != slot))
        {
            facts.insert("foreign");
        }
    }
    let elsewhere = plan
        .timers
        .iter()
        .map(|t| t.action.0)
        .chain(plan.mutations.iter().filter_map(|m| m.then).map(|a| a.0))
        .chain(plan.module_events.iter().map(|m| m.action.0))
        .chain(plan.tools.iter().map(|t| t.action.0))
        .chain(plan.sequences.iter().filter_map(|s| s.ended).map(|a| a.0));
    if elsewhere
        .into_iter()
        .any(|action| own.contains_key(&action))
        || plan
            .mutations
            .iter()
            .any(|m| owners.contains_key(&m.slot.0))
    {
        facts.insert("foreign");
    }
    // Each gesture: a press is on a button or, on a routed page, a discrete control; its
    // action reads controls' slots directly; the slots it assigns change during a replay.
    let mut targets = BTreeSet::new();
    let mut read = BTreeSet::new();
    let mut replayed: BTreeSet<u32> = owners.keys().copied().collect();
    let mut recorded = false;
    for (site, node) in plan.nodes.iter().enumerate() {
        for id in node.handlers.iter() {
            let handler = plan.handler(id);
            if own.get(&handler.action.0).is_some_and(|(_, owner)| {
                *owner != site || !matches!(handler.event, EventKind::Input | EventKind::Change)
            }) {
                facts.insert("foreign");
            }
            if !matches!(
                handler.event,
                EventKind::Press
                    | EventKind::Submit
                    | EventKind::Key
                    | EventKind::Keycapture
                    | EventKind::Keyup
            ) {
                continue;
            }
            targets.insert(site);
            if handler.event == EventKind::Press {
                let button = crate::projection::nodes::plan_element(plan, &node)
                    .is_ok_and(|(tag, _)| tag == "button");
                let discrete = routed && control(plan, site, &node) == Some(Some(Kind::Choice));
                if !button && !discrete {
                    facts.insert("other-target");
                }
            }
            if matches!(handler.event, EventKind::Press | EventKind::Submit) {
                recorded = true;
                let action = plan.action(handler.action);
                replayed.extend(action.writes.iter().map(|w| plan.write(w).slot.0));
            }
            for code in active::handler_codes(plan, &handler) {
                for derive in active::access(plan, code, Opcode::LoadDerive) {
                    if reads(plan.derives[derive as usize].body)
                        .iter()
                        .any(|s| owners.contains_key(s))
                    {
                        facts.insert("derived");
                    }
                }
                read.extend(reads(code));
            }
        }
    }
    if facts.contains("choice") && !recorded {
        facts.insert("unrecorded");
    }
    // Nothing else about a control or a gesture target reads state a replay changes: a
    // slot a control binds, or one a recorded press or submit assigns.
    let changes = |code: Code| reads(code).iter().any(|slot| replayed.contains(slot));
    if plan.router.is_some_and(|slot| replayed.contains(&slot.0)) {
        // The route decides which panes are present and can act.
        facts.insert("dependent-presence");
    }
    let judged: BTreeSet<usize> = controls.keys().copied().chain(targets).collect();
    for &site in &judged {
        let nid = NodesId(site as u32);
        let node = plan.node(nid);
        let slot = controls.get(&site).copied().flatten();
        for (binding, code) in codes(plan, &node) {
            // The model binding, and a row the compiler implies from it, load the control's
            // own slot.
            let own = slot.is_some()
                && code == binding.expr
                && binding.kind == BindingKind::Prop
                && bound_slot(plan, site, &binding) == slot
                && (!binding.written
                    || [PropId::Checked as u16, PropId::Value as u16].contains(&binding.id));
            if !own && changes(code) {
                facts.insert("dependent-attribute");
            }
        }
        let (elements, regions) = enclosing(plan, plan.node_parent(nid), plan.node_arm(nid));
        if regions.iter().any(|region| {
            let region = &plan.regions[*region];
            changes(region.subject) || changes(region.key)
        }) {
            facts.insert("dependent-presence");
        }
        if elements.iter().any(|element| {
            codes(plan, &plan.node(NodesId(*element as u32)))
                .into_iter()
                .any(|(_, code)| changes(code))
        }) {
            facts.insert("dependent-ancestor");
        }
    }
    // Its options and children, and the regions among them.
    for (site, node) in plan.nodes.iter().enumerate() {
        let nid = NodesId(site as u32);
        let (elements, _) = enclosing(plan, plan.node_parent(nid), plan.node_arm(nid));
        if judged.contains(&site) || !elements.iter().any(|element| judged.contains(element)) {
            continue;
        }
        if codes(plan, &node)
            .into_iter()
            .any(|(_, code)| changes(code))
        {
            facts.insert("dependent-children");
        }
    }
    for (id, region) in plan.regions.iter().enumerate() {
        let rid = exact_plan::RegionsId(id as u32);
        let (elements, _) = enclosing(plan, plan.region_parent(rid), plan.region_arm(rid));
        if elements.iter().any(|element| judged.contains(element))
            && (changes(region.subject) || changes(region.key))
        {
            facts.insert("dependent-children");
        }
    }
    let rules: Vec<Rule<'static>> = serde_json::from_str(include_str!("admission.json")).unwrap();
    let rule = rules
        .into_iter()
        .find(|r| r.when.iter().all(|fact| facts.contains(fact)))
        .expect("the empty condition covers every plan");
    let decision = decide(&rule, absent());
    let awaited = decision.awaited.is_some();
    let fields: BTreeMap<_, _> = owners
        .iter()
        .filter(|(slot, _)| !awaited && read.contains(slot))
        .map(|(&slot, &site)| (site, slot))
        .collect();
    // A native click toggles a discrete control before its change reader receives the value.
    let frozen = fields
        .iter()
        .filter(|(site, _)| {
            routed
                && plan
                    .node(NodesId(**site as u32))
                    .handlers
                    .iter()
                    .any(|id| plan.handler(id).event == EventKind::Press)
        })
        .map(|(&site, &slot)| (site, slot))
        .collect();
    Admission {
        frozen,
        interactive: !owners.is_empty() || !judged.is_empty(),
        decision,
        fields,
    }
}

const AWAITED: &str = "early-control-interference: bind each control's value or checked to its own root state, make its reader only store its argument there, read a text field at input, let nothing else about a control or a button read state a control or a press changes, and read state directly from a button or discrete control.";

#[cfg(test)]
mod tests {
    use super::*;

    fn class(routes: bool, state: &str, view: &str) -> &'static str {
        let routes = if routes {
            "routes nav\n  home \"/\"\n"
        } else {
            ""
        };
        let source = format!("{routes}component App\n{state}  view\n    column\n{view}");
        let raw = contract::compile(&source).expect(&source);
        for_plan(&Plan::new(&raw)).decision.class
    }

    const PAIR: &str = "  state a = false\n  state b = false\n  state saved = \"\"\n  action setA(v: bool)\n    a = v\n  action setB(v: bool)\n    b = v\n  action save\n    saved = `${a},${b}`\n";
    const TEXT: &str =
        "  state name = \"\"\n  state saved = \"\"\n  action save\n    saved = name\n";
    const SAVE: &str = "      button \"Save\" press=save\n";

    fn boxes(second: &str) -> String {
        format!(
            "      input type=\"checkbox\" checked=a change=setA aria-label=\"A\"\n{second}{SAVE}"
        )
    }

    #[test]
    fn a_page_of_plain_controls_is_admitted_routed_or_not() {
        let plain = boxes("      input type=\"checkbox\" checked=b change=setB aria-label=\"B\"\n");
        assert_eq!(class(true, PAIR, &plain), "choices");
        assert_eq!(class(false, PAIR, &plain), "choices");
        let field = format!("  action edit(v: string)\n    name = v\n{TEXT}");
        let view = format!("      input value=name input=edit aria-label=\"Name\"\n{SAVE}");
        assert_eq!(class(true, &field, &view), "editors");
        assert_eq!(class(false, &field, &view), "editors");
        assert_eq!(class(true, TEXT, SAVE), "no-reader");
    }

    #[test]
    fn a_numeric_range_binds_its_slot_through_the_string_conversion() {
        let state = "  state amount = 1\n  state saved = 0\n  action edit(v: number)\n    amount = v\n  action save\n    saved = amount\n";
        let view = format!(
            "      input type=\"range\" value=amount input=edit aria-label=\"Amount\"\n{SAVE}"
        );
        assert_eq!(class(true, state, &view), "choices");
        let offset = view.replace("value=amount", "value=(amount + 1)");
        assert_eq!(class(true, state, &offset), "indirect-binding");
    }

    /// Each clause of the definition refuses the page that fails it alone.
    #[test]
    fn each_clause_refuses_a_control_that_is_not_plain() {
        let second = |rest: &str| {
            boxes(&format!(
                "      input type=\"checkbox\" checked=b change=setB aria-label=\"B\"{rest}\n"
            ))
        };
        for (clause, routed, state, view) in [
            ("dependent-attribute", true, PAIR.to_string(), second(" disabled=a")),
            ("dependent-attribute", false, PAIR.to_string(), second(" disabled=a")),
            ("dependent-attribute", true, PAIR.to_string(), second(" inert=a")),
            (
                "dependent-presence",
                true,
                PAIR.to_string(),
                boxes("      if !a\n        input type=\"checkbox\" checked=b change=setB aria-label=\"B\"\n"),
            ),
            (
                "dependent-ancestor",
                true,
                PAIR.to_string(),
                boxes("      column inert=a\n        input type=\"checkbox\" checked=b change=setB aria-label=\"B\"\n"),
            ),
            ("shared-slot", true, PAIR.to_string(), second("").replace("checked=b", "checked=a")),
            ("indirect-binding", true, PAIR.to_string(), second("").replace("checked=b", "checked=(!b)")),
            (
                "foreign-writer",
                true,
                PAIR.replace("    saved = `${a},${b}`\n", "    saved = `${a},${b}`\n    b = false\n"),
                second(""),
            ),
            (
                "reader-form",
                true,
                PAIR.replace("    b = v\n", "    if v\n      b = v\n"),
                second(""),
            ),
            (
                "reader-form",
                true,
                PAIR.replace("    b = v\n", "    b = v\n    saved = \"b\"\n"),
                second(""),
            ),
            (
                "reader-form",
                true,
                PAIR.replace("  action setB(v: bool)\n    b = v\n", ""),
                second("").replace(" change=setB", ""),
            ),
            (
                "foreign-writer",
                true,
                PAIR.to_string(),
                second("").replace(" change=setB", ""),
            ),
            (
                "gesture-derive",
                true,
                format!("  derive shown = a\n{}", PAIR.replace("${a},", "${shown},")),
                second(""),
            ),
            (
                "unrecorded-choice",
                true,
                PAIR.to_string(),
                second("").replace(SAVE, ""),
            ),
        ] {
            assert_eq!(class(routed, &state, &view), clause, "{state}{view}");
        }
        let field = format!("  action edit(v: string)\n    name = v\n{TEXT}");
        let view =
            format!("      input value=name input=edit press=save aria-label=\"Name\"\n{SAVE}");
        assert_eq!(class(true, &field, &view), "gesture-target");
        // A text field read only by `change` is refused, routed or not; one read at input
        // as well is plain.
        let offered = view.replace(" input=edit press=save", " change=edit");
        assert_eq!(class(true, &field, &offered), "change-only-text");
        assert_eq!(class(false, &field, &offered), "change-only-text");
        let both = view.replace(" input=edit press=save", " input=edit change=edit");
        assert_eq!(class(true, &field, &both), "editors");
        let refuses = format!("  state zero = 0\n  action edit(v: string)\n    name = v\n    saved = `${{1 / zero}}`\n{TEXT}");
        let view = format!("      input value=name input=edit aria-label=\"Name\"\n{SAVE}");
        assert_eq!(class(true, &refuses, &view), "reader-form");
    }

    /// A slot a recorded press assigns changes during a replay as a control's slot does.
    #[test]
    fn a_press_that_assigns_state_a_control_depends_on_is_refused() {
        let state = PAIR
            .replace(
                "    saved = `${a},${b}`\n",
                "    saved = `${a},${b}`\n    busy = true\n",
            )
            .replace("  state saved", "  state busy = false\n  state saved");
        let view = boxes(
            "      input type=\"checkbox\" checked=b change=setB disabled=busy aria-label=\"B\"\n",
        );
        assert_eq!(class(true, &state, &view), "dependent-attribute");
        let state = format!("  action go\n    nav = push(nav, \"/\")\n{PAIR}");
        let view = boxes("      button \"Go\" press=go\n");
        assert_eq!(class(true, &state, &view), "dependent-presence");
    }

    /// The plain build line of a page with these two checkboxes.
    fn terminal(second: &str) -> String {
        let dir = tempfile::tempdir().unwrap();
        let manifest = r#"{"name":"Note","app":{"id":"dev.exact.fixture.note","name":"Note"}}"#;
        std::fs::write(dir.path().join("app.json"), manifest).unwrap();
        let source = format!("routes nav\n  home \"/\"\ncomponent App\n  state a = false\n  state b = false\n  state saved = false\n  action edit(v: bool)\n    a = v\n  action other(v: bool)\n    b = v\n  action save\n    saved = a\n  view\n    column\n      input type=\"checkbox\" checked=a change=edit aria-label=\"A\"\n      input type=\"checkbox\" checked={second} aria-label=\"B\"\n      button \"Save\" press=save\n");
        std::fs::write(dir.path().join("app.contract"), source).unwrap();
        let built = crate::build(&crate::Build {
            app: dir.path().into(),
            out: dir.path().join("site"),
            development: false,
            fragment: None,
        });
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
        built.text
    }

    #[test]
    fn the_terminal_names_the_failed_clause_only_outside_admission() {
        let shared = terminal("a change=edit");
        let (built, note) = shared.split_once('\n').expect(&shared);
        assert!(built.starts_with("Built "), "{shared}");
        assert!(
            note.starts_with("note: early-control-interference in "),
            "{shared}"
        );
        assert!(note.contains("index.html"), "{shared}");
        assert!(note.contains("(shared-slot: two controls bind one state slot): published without ordered early input; bind each control's value or checked to its own root state"), "{shared}");
        let own = terminal("b change=other");
        assert!(own.starts_with("Built ") && !own.contains('\n'), "{own}");
    }

    /// A publisher built without the admitted writer cannot publish unnoticed (LLP
    /// 1172.011.000 §9): every rule's decision, an admitted class's included, is outside
    /// admission with the one clause that names the build, so every document with a decision
    /// gets a note whose fix is the build's; and the result is headed by the same words. Seeds,
    /// each refused: the ordinary publisher's decision of an admitted class has no clause and
    /// no note, and its result carries no mark.
    #[test]
    fn seeded_publisher_without_the_admitted_writer_says_so_of_every_document() {
        let rules: Vec<Rule<'static>> =
            serde_json::from_str(include_str!("admission.json")).unwrap();
        assert!(rules.iter().any(|rule| !rule.awaited));
        let mut seeded = 0;
        for rule in &rules {
            let decision = decide(rule, Some(WRITER_ABSENT));
            assert_eq!(decision.clause, Some(WRITER_ABSENT), "{}", rule.class);
            let note = notes([("index.html", &decision)].into_iter());
            let expected = format!("\nnote: early-control-interference in index.html ({}: {WRITER_ABSENT}): published without ordered early input; {REBUILD}", rule.class);
            assert_eq!(note, expected);
            let ordinary = decide(rule, None);
            assert_eq!(ordinary.clause, rule.clause, "{}", rule.class);
            assert_eq!(ordinary.awaited.is_some(), rule.awaited, "{}", rule.class);
            if !rule.awaited {
                assert_eq!(notes([("index.html", &ordinary)].into_iter()), "");
                seeded += 1;
            }
        }
        assert_eq!(seeded, 4, "the admitted classes");
        let headed = |absent| {
            let (mut text, mut result) =
                ("Built 1 file".to_owned(), serde_json::json!({"closure": 1}));
            mark(&mut text, &mut result, absent);
            (text, serde_json::to_string(&result).unwrap())
        };
        assert_eq!(
            headed(None),
            ("Built 1 file".into(), r#"{"closure":1}"#.into())
        );
        let (text, result) = headed(Some(WRITER_ABSENT));
        assert_eq!(text, format!("{WRITER_ABSENT}\nBuilt 1 file"));
        assert!(
            result.starts_with(
                r#"{"admitted_control_writer":"absent: this publisher was built without"#
            ),
            "{result}"
        );
        // This test binary is the ordinary publisher.
        assert_eq!(absent(), None);
    }

    /// A refused operation's result is null, and a publisher without the admitted writer
    /// leaves it null: the text's first line says what the build is. Seed, refused: the
    /// mark written into a null result, which makes a refusal read as a result.
    #[test]
    fn seeded_mark_leaves_a_refused_result_null() {
        let (mut text, mut result) = ("refused".to_owned(), serde_json::Value::Null);
        mark(&mut text, &mut result, Some(WRITER_ABSENT));
        assert_eq!(text, format!("{WRITER_ABSENT}\nrefused"));
        assert!(result.is_null(), "{result}");
    }
}
