use super::generate::{self, Case};
use exact_engine_api::host_seams::vm::instructions;
use exact_engine_api::host_seams::web_runtime::WebDom as Kernel;
use exact_engine_api::host_seams::InstanceStep;
use exact_engine_api::host_seams::{web_runtime::WebRunner as Runner, Value as Vm};
use exact_plan::{
    BindingKind, Code, EventKind, NodesId, NodesRow, Opcode, Plan, RegionKind, RegionsId, Stdlib,
    StrId,
};
use exact_scene_schema::{dom::ViewId, NodeType, PropId};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
struct BrowserEntry {
    tab: String,
    stack: Vec<(u64, String)>,
    router: exact_route::Router,
    kept: BTreeMap<u64, KeptRow>,
}
type KeptRow = BTreeMap<usize, String>;
type KeptControls = BTreeMap<NodesId, (usize, RegionsId)>;

fn prop(plan: &Plan, node: &NodesRow, id: PropId) -> Option<Code> {
    node.bindings
        .iter()
        .map(|b| plan.binding(b))
        .find(|b| b.kind == BindingKind::Prop && b.id == id as u16)
        .map(|b| b.expr)
}

fn ops(plan: &Plan, code: Code) -> Vec<(Opcode, u64)> {
    instructions(plan.code(code))
        .map(|i| {
            let i = i.unwrap();
            (i.op, i.args[0])
        })
        .collect()
}

fn sensitive(plan: &Plan, node: &NodesRow) -> bool {
    let property = |id, test: fn(&str) -> bool| {
        prop(plan, node, id).is_some_and(|code| match ops(plan, code).as_slice() {
            [(Opcode::Str, literal), (Opcode::Return, _)] => test(plan.str(StrId(*literal as u32))),
            _ => true,
        })
    };
    let text = node.node_type == NodeType::TextInput as u8;
    text && property(PropId::Type, |value| value.eq_ignore_ascii_case("password"))
        || (text || node.node_type == NodeType::Control as u8)
            && property(PropId::Autocomplete, |value| {
                value.split_ascii_whitespace().any(|token| {
                    let token = token.to_ascii_lowercase();
                    token.starts_with("cc-")
                        || matches!(
                            token.as_str(),
                            "off"
                                | "one-time-code"
                                | "current-password"
                                | "new-password"
                                | "transaction-currency"
                                | "transaction-amount"
                        )
                })
            })
}

fn visit_frame(plan: &Plan, slot: usize) -> Option<RegionsId> {
    let router = u64::from(plan.router?.0);
    let mut owner = plan.slots[slot].owner;
    let mut frames = vec![];
    while let Some(arm) = owner {
        let id = plan.arm(arm).region;
        let region = plan.region(id);
        frames.push(id);
        owner = region.arm;
    }
    let rows: Vec<_> = frames
        .iter()
        .enumerate()
        .filter(|(_, id)| plan.region(**id).kind == RegionKind::Each)
        .collect();
    let &[(depth, &stack), ..] = rows.as_slice() else {
        return None;
    };
    let keyed_by_first_field = |id| {
        ops(plan, plan.region(id).key)
            == [
                (Opcode::LoadItem, 0),
                (Opcode::Field, 0),
                (Opcode::Return, 0),
            ]
    };
    if !keyed_by_first_field(stack) {
        return None;
    }
    match ops(plan, plan.region(stack).subject).as_slice() {
        [(Opcode::LoadSlot, root), (Opcode::Call, verb), (Opcode::Return, _)]
            if *root == router && *verb == Stdlib::Stack as u64 && rows.len() == 1 =>
        {
            Some(stack)
        }
        [(Opcode::LoadItem, tab), (Opcode::Field, 1), (Opcode::Return, _)] => {
            let tab = *frames.get(depth + 1 + *tab as usize)?;
            (rows.len() == 2
                && *rows[1].1 == tab
                && keyed_by_first_field(tab)
                && ops(plan, plan.region(tab).subject)
                    == [
                        (Opcode::LoadSlot, router),
                        (Opcode::Field, 1),
                        (Opcode::Return, 0),
                    ])
            .then_some(stack)
        }
        _ => None,
    }
}

// The fixture exposes its own slot as a text input bound directly to that slot.
// LLP 1172.007.000 D1 admits one instance per visit and excludes sensitive plans.
fn kept_controls(plan: &Plan) -> KeptControls {
    if !plan.slots.iter().any(|slot| slot.owner.is_some())
        || plan.nodes.iter().any(|node| sensitive(plan, &node))
    {
        return KeptControls::new();
    }
    plan.nodes
        .iter()
        .enumerate()
        .filter_map(|(i, node)| {
            if node.node_type != NodeType::TextInput as u8
                || !node
                    .handlers
                    .iter()
                    .any(|id| plan.handler(id).event == EventKind::Input)
            {
                return None;
            }
            let code = ops(plan, prop(plan, &node, PropId::Value)?);
            let [(Opcode::LoadSlot, slot), (Opcode::Return, _)] = code.as_slice() else {
                return None;
            };
            let slot = *slot as usize;
            Some((NodesId(i as u32), (slot, visit_frame(plan, slot)?)))
        })
        .collect()
}

#[test]
fn tabs_own_editors_follow_plan_eligibility() {
    let source = include_str!("../../../apps/web-fixture/tabs/app.contract");
    let count = |source: &str| kept_controls(&contract::compile(source).unwrap()).len();
    assert_eq!(count(source), 1);
    let input = "input aria-label=\"Draft\"";
    let draft = "Draft(active=e.id == top(nav).id)";
    assert_eq!(source.matches(input).count(), 1);
    assert_eq!(source.matches(draft).count(), 1);
    assert_eq!(
        count(&source.replacen(input, "input type=\"password\" aria-label=\"Draft\"", 1)),
        0
    );
    assert_eq!(
        count(&source.replacen(
            draft,
            &format!("for copy in [1, 2] key=copy\n                {draft}"),
            1
        )),
        0
    );
}

fn own_editors(runner: &Runner<()>, controls: &KeptControls) -> Vec<(u64, usize, ViewId, String)> {
    if controls.is_empty() {
        return vec![];
    }
    runner
        .sites_all()
        .into_iter()
        .filter_map(|(view, site, path)| {
            let &(slot, frame) = controls.get(&site)?;
            let visit = path
                .iter()
                .find_map(|step| match step {
                    InstanceStep::Row {
                        region,
                        key: Vm::Number(key),
                    } if *region == frame => Some(*key as u64),
                    _ => None,
                })
                .expect("a visit-owned editor has a numeric visit key");
            let value = runner
                .kernel()
                .node(view)?
                .props
                .str(PropId::Value)
                .unwrap_or("");
            Some((visit, slot, view, value.to_owned()))
        })
        .collect()
}

fn restore_rows(
    runner: &mut Runner<()>,
    controls: &KeptControls,
    rows: impl IntoIterator<Item = (u64, KeptRow)>,
) -> Result<(), String> {
    let editors: BTreeMap<_, _> = own_editors(runner, controls)
        .into_iter()
        .map(|(visit, slot, view, value)| ((visit, slot), (view, value)))
        .collect();
    for (visit, row) in rows {
        for (slot, value) in row {
            let (view, current) = editors.get(&(visit, slot)).ok_or_else(|| {
                format!("visit {visit} has no mounted editor for kept slot {slot}")
            })?;
            if *current != value {
                edit(runner, *view, &value)?;
            }
        }
    }
    Ok(())
}
pub fn admission(plan: &exact_plan::Plan, raw: &str) -> Value {
    let address = raw.split_once('#').map_or(raw, |(address, _)| address);
    match exact_engine_host::web_entry_url(plan, address) {
        Ok(url) => json!({"status":200,"url":url}),
        Err(r) => {
            json!({"status":if r.reason == exact_location::Reason::UnknownRoute {404}else{400},
            "refusal":{"reason":format!("{:?}",r.reason),"detail":r.detail,"fix":r.fix}})
        }
    }
}
struct Trace {
    runner: Runner<()>,
    url: String,
    visits: Vec<(u64, String)>,
    names: BTreeMap<u64, u64>,
    next: u64,
    top: u64,
    requests: Vec<Value>,
    spent: BTreeSet<u64>,
    retired: BTreeSet<u64>,
    deliveries: Vec<Value>,
    frames: Vec<Value>,
    entry: Value,
    title: String,
    history_position: usize,
    browser: Vec<BrowserEntry>,
    missing_pushes: Vec<(usize, String)>,
    kept_controls: KeptControls,
}
impl Trace {
    fn traverse(&mut self, index: usize, notes: bool) -> Result<Option<u64>, String> {
        let entry = &self.browser[index];
        let (target, url) = entry.stack.last().unwrap();
        if entry.tab != self.browser[self.history_position].tab {
            press(&mut self.runner, &format!("tab-{}", entry.tab))?;
        }
        let router = self.runner.carry().router.unwrap();
        let selected = exact_route::stack(&router);
        if let Some(visit) = selected
            .iter()
            .find(|v| self.names[&v.id] == *target && v.url == *url)
        {
            self.runner
                .host_back_to(selected.last().unwrap().id, visit.id)
                .map_err(|e| format!("{e:?}"))?;
            return Ok(None);
        }
        // LLP 1172.007.000 I17 restores an absent id at its recorded URL when the
        // selected stack matches the entry's ancestors by id and address.
        let redo = !router
            .tabs
            .iter()
            .flat_map(|tab| &tab.stack)
            .any(|v| self.names[&v.id] == *target)
            && selected
                .iter()
                .map(|v| (self.names[&v.id], v.url.as_str()))
                .eq(entry.stack[..entry.stack.len() - 1]
                    .iter()
                    .map(|(id, url)| (*id, url.as_str())));
        let (target, url) = (*target, url.clone());
        let row = entry.kept.get(&target).cloned();
        let attempted = redo && self.push(&url, notes)?;
        if !attempted {
            self.runner.host_go(&url).map_err(|e| format!("{e:?}"))?;
        }
        // At the already-selected address the engine can keep the same top.
        let pushed = attempted
            && selected.last().is_none_or(|visit| {
                if visit.url != url {
                    return true;
                }
                let after = self.runner.carry().router.unwrap();
                exact_route::top(&after).is_some_and(|top| top.id != visit.id)
            });
        if redo && !pushed {
            self.missing_pushes.push((self.frames.len(), url.clone()));
        }
        if let Some(row) = row {
            let after = self.runner.carry().router.unwrap();
            let top = exact_route::top(&after).unwrap();
            if top.url == url
                && !router
                    .tabs
                    .iter()
                    .flat_map(|tab| &tab.stack)
                    .any(|v| v.id == top.id)
            {
                restore_rows(&mut self.runner, &self.kept_controls, [(top.id, row)])?;
            }
        }
        // The engine mints its own id. The frame names it with the entry's id.
        Ok(pushed.then_some(target))
    }

    fn push(&mut self, url: &str, notes: bool) -> Result<bool, String> {
        if notes {
            let Some(id) = url.rsplit('/').next().and_then(|s| s.parse::<f64>().ok()) else {
                return Ok(false);
            };
            self.runner
                .act("open", vec![Vm::Number(id)])
                .map_err(|e| format!("{e:?}"))?;
        } else if self.runner.kernel().find_first_by_test_id("push").is_some() {
            self.move_control("push", url)?;
        } else {
            let control = match url {
                "/products/a" => "push-product",
                "/collections/a" => "push-collection",
                _ => return Ok(false),
            };
            press(&mut self.runner, control)?;
        }
        Ok(true)
    }

    fn move_control(&mut self, op: &str, url: &str) -> Result<(), String> {
        self.runner
            .act("choose", vec![Vm::str(url)])
            .map_err(|e| format!("{e:?}"))?;
        press(
            &mut self.runner,
            if op == "replace" { "replaceTo" } else { op },
        )
    }

    fn frame(&mut self, arrival: Option<usize>, redo: Option<u64>) {
        let mut removed = vec![];
        if let Some(c) = self.runner.take_router_change() {
            self.url = c.location();
            self.top = c.top;
            let mut minted: Vec<_> = c
                .visits
                .iter()
                .map(|(id, _)| *id)
                .filter(|id| !self.names.contains_key(id))
                .collect();
            minted.sort_unstable();
            for id in minted {
                let name = redo.filter(|_| id == c.top).unwrap_or(self.next);
                self.next = self.next.max(name + 1);
                self.names.insert(id, name);
            }
            let router = self.runner.carry().router.unwrap();
            let stack = exact_route::stack(&router)
                .iter()
                .map(|v| (self.names[&v.id], v.url.clone()))
                .collect::<Vec<_>>();
            let entry = BrowserEntry {
                tab: router.tab.clone(),
                stack,
                router,
                kept: BTreeMap::new(),
            };
            if let Some(index) = arrival {
                self.history_position = index;
            } else if let Some(old) = self.browser.get(self.history_position) {
                let same_tab = old.tab == entry.tab;
                let top = entry.stack.last().unwrap();
                let target = if same_tab && entry.stack.len() < old.stack.len() {
                    self.browser[..self.history_position]
                        .iter()
                        .rposition(|e| e.stack.last() == Some(top))
                } else {
                    None
                };
                let pushed = entry.stack.len() > old.stack.len()
                    && entry.stack.iter().zip(&old.stack).all(|(a, b)| a.0 == b.0);
                if let Some(index) = target {
                    self.history_position = index;
                } else if !same_tab || pushed {
                    self.history_position += 1;
                    self.browser.truncate(self.history_position);
                }
            }
            if self.history_position == self.browser.len() {
                self.browser.push(entry);
            } else {
                self.browser[self.history_position] = entry;
            }
            self.visits = c.visits;
            removed = c.removed.into_iter().map(|id| self.names[&id]).collect();
        } else if let Some(index) = arrival {
            self.browser[index] = self.browser[self.history_position].clone();
            self.history_position = index;
        }
        let kept = &mut self.browser[self.history_position].kept;
        kept.clear();
        for (visit, slot, _, value) in own_editors(&self.runner, &self.kept_controls) {
            kept.entry(self.names[&visit])
                .or_default()
                .insert(slot, value);
        }
        self.requests.extend(self.runner.take_requests().into_iter().map(|w|json!({"ticket":w.ticket,"method":w.request.method,"url":w.request.url,"headers":w.request.headers,"body":String::from_utf8(w.request.body).unwrap(),"forced":w.forced})));
        // A retired request's abort is a completion: the host delivers it and the door answers Cancelled.
        let tickets: Vec<u64> = self
            .requests
            .iter()
            .map(|w| w["ticket"].as_u64().unwrap())
            .collect();
        for ticket in tickets {
            if !self.spent.contains(&ticket)
                && !self.runner.holds(ticket)
                && self.retired.insert(ticket)
            {
                let aborted = exact_engine_api::host_seams::Outcome::Failed {
                    kind: exact_engine_api::host_seams::FailureKind::Refused,
                    message: "aborted".into(),
                };
                self.runner
                    .fulfill(ticket, aborted)
                    .expect("a retired ticket's abort is dropped");
                self.deliveries
                    .push(json!({"ticket":ticket,"verdict":"Cancelled"}));
            }
        }
        let read = |id: &str, prop| {
            self.runner
                .kernel()
                .find_by_test_id(id)
                .into_iter()
                .filter_map(|key| self.runner.kernel().node_by_key(key))
                .find(|n| !self.runner.inactive(n.id))
                .and_then(|n| n.props.str(prop))
                .unwrap_or("")
                .to_owned()
        };
        let visible = if self.url.starts_with("/items/") {
            "item"
        } else if self.url.starts_with("/notes/") {
            "note"
        } else if self.url.starts_with("/about") {
            "about"
        } else {
            "home"
        };
        let mut nodes: Vec<Value> = Vec::new();
        fn collect_nodes(dom: &Kernel, id: ViewId, out: &mut Vec<Value>) {
            let Some(n) = dom.node(id) else { return };
            if n.style.display == exact_style_api::Display::None {
                return;
            }
            let disabled = n.props.bool(PropId::Disabled) == Some(true);
            let press = n.node_type == NodeType::Pressable
                || (n.node_type == NodeType::Control
                    && n.props.str(PropId::Type) == Some("button"));
            let input = !disabled
                && matches!(
                    n.node_type,
                    NodeType::Pressable | NodeType::TextInput | NodeType::Control
                );
            out.push(json!({
                "id": n.props.str(PropId::TestId).unwrap_or(""),
                "text": n.props.str(PropId::Text).unwrap_or(""),
                "input": input,
                "press": press,
            }));
            for &child in n.child_ids() {
                collect_nodes(dom, child, out);
            }
        }
        for root in self.runner.kernel().roots() {
            collect_nodes(self.runner.kernel(), root, &mut nodes);
        }
        let notes =
            self.runner.plan().resources.len() > 1 && self.runner.plan().mutations.len() == 1;
        let visits: Vec<_> = self
            .visits
            .iter()
            .map(|(id, url)| (self.names[id], url))
            .collect();
        self.frames.push(json!({"entry":self.entry,"url":self.url,"visits":visits,"visit":self.names[&self.top],"removed":removed,
            "painted":nodes.iter().filter_map(|n|n["text"].as_str().filter(|s|!s.is_empty())).collect::<BTreeSet<_>>(),"plain":nodes,"heading":read("heading",PropId::Text),"pending":read("pending",PropId::Text),"failed":read("failed",PropId::Text),"title":self.title,"count":read("count",PropId::Text),"value":read("title",PropId::Value),"visible":visible,
            "historyPosition":self.history_position,"historyEntries":self.browser.len(),"requests":self.requests,"cancelled":self.retired,"deliveries":self.deliveries}));
        if self.runner.plan().slots.iter().any(|s| s.owner.is_some()) {
            self.frames.last_mut().unwrap()["detail"] = self
                .runner
                .resource("product")
                .map(|v| {
                    if let Vm::Record(f) = v {
                        json!([f[0].as_str().unwrap(), f[1].as_str().unwrap()])
                    } else {
                        json!(["", ""])
                    }
                })
                .unwrap();
        }
        if notes {
            let f = self.frames.last_mut().unwrap();
            f["list"] = json!([read("title-1", PropId::Text), read("title-2", PropId::Text)]);
            f["error"] = json!(read("error", PropId::Text));
            f["detail"] = self
                .runner
                .resource("detail")
                .map(|v| {
                    if let Vm::Record(f) = v {
                        json!([
                            if let Vm::Number(n) = f[0] { n } else { 0. },
                            f[1].as_str().unwrap()
                        ])
                    } else {
                        json!([0, ""])
                    }
                })
                .unwrap_or(json!([0, ""]));
        }
    }
    fn step(&mut self, step: &Value, notes: bool) -> Result<(), String> {
        let op = step["op"].as_str().unwrap();
        let (mut arrival, mut redo) = (None, None);
        let raw = step["url"].as_str().unwrap_or("");
        match op {
            "reply" => {
                let ticket = step["ticket"].as_u64().unwrap();
                let verdict = if self.spent.contains(&ticket) {
                    "Consumed"
                } else if !self.runner.holds(ticket) {
                    "Cancelled"
                } else {
                    self.spent.insert(ticket);
                    let w = self
                        .requests
                        .iter()
                        .find(|w| w["ticket"] == ticket)
                        .ok_or("reply names no released ticket")?;
                    let id = w["url"].as_str().unwrap().rsplit('/').next().unwrap();
                    let body = if !step["body"].is_null() {
                        step["body"].clone()
                    } else if id == "notes" {
                        json!([{"id":1,"title":"One"},{"id":2,"title":"Two"}])
                    } else {
                        json!({"id":if id=="1"{json!(1)}else if id=="2"{json!(2)}else{json!(id)},"title":format!("Answer {ticket}")})
                    };
                    self.runner
                        .fulfill(
                            ticket,
                            if step["status"] == 0 {
                                exact_engine_api::host_seams::Outcome::Failed {
                                    kind: exact_engine_api::host_seams::FailureKind::Network,
                                    message: "scheduled failure".into(),
                                }
                            } else {
                                exact_engine_api::host_seams::Outcome::Response(
                                    exact_engine_api::host_seams::Response {
                                        status: step["status"].as_u64().unwrap_or(200) as u16,
                                        headers: vec![],
                                        body: body.to_string().into_bytes(),
                                    },
                                )
                            },
                        )
                        .map_err(|e| format!("{e:?}"))?;
                    "Accepted"
                };
                self.deliveries
                    .push(json!({"ticket":ticket,"verdict":verdict}));
            }
            "quiet" => {}
            "reload" => {
                let entry = &self.browser[self.history_position];
                let carried = exact_engine_api::host_seams::web_runtime::Carried {
                    router: Some(entry.router.clone()),
                    ..Default::default()
                };
                let plan = self.runner.plan().clone();
                self.entry = admission(&plan, &self.url);
                self.runner = Runner::boot_carrying(
                    plan,
                    (),
                    Kernel::with_monospace(),
                    Default::default(),
                    &self.url,
                    carried,
                )
                .map_err(|e| format!("{e:?}"))?;
                // Carried holds root slots and tab-panel slots. The draft is in a
                // visit row, so replay it through that instance's authored editor.
                let rows = entry
                    .router
                    .tabs
                    .iter()
                    .flat_map(|tab| &tab.stack)
                    .filter_map(|v| Some((v.id, entry.kept.get(&self.names[&v.id])?.clone())));
                restore_rows(&mut self.runner, &self.kept_controls, rows)?;
                if !self.runner.route_matches(&self.url) {
                    self.entry["status"] = json!(404);
                }
                self.requests.clear();
                self.spent.clear();
                self.retired.clear();
                self.deliveries.clear();
            }
            "press" => {
                press(&mut self.runner, step["id"].as_str().unwrap())?;
            }
            "back" | "forward" => {
                arrival = if op == "back" {
                    self.history_position.checked_sub(1)
                } else {
                    Some(self.history_position + 1).filter(|i| *i < self.browser.len())
                };
                if let Some(index) = arrival {
                    redo = self.traverse(index, notes)?;
                }
            }
            "land" => {
                self.runner.land_then();
            }
            "edit" if self.runner.plan().slots.iter().any(|s| s.owner.is_some()) => {
                if let Some(key) = self.runner.kernel().find_first_by_test_id("title") {
                    let id = self.runner.kernel().node_by_key(key).unwrap().id;
                    edit(&mut self.runner, id, step["value"].as_str().unwrap())?;
                }
            }
            "edit" => {
                self.runner
                    .act("edit", vec![Vm::str(step["value"].as_str().unwrap())])
                    .map_err(|e| format!("{e:?}"))?;
            }
            "increment" | "save" | "refresh" | "cancelPrerequisite" => {
                self.runner
                    .act(if op == "refresh" { "refreshItem" } else { op }, vec![])
                    .map_err(|e| format!("{e:?}"))?;
            }
            "push" | "replace" | "go" | "open" => {
                let plan = self.runner.plan();
                if let Ok(url) = exact_engine_host::canonical_url(plan, Some(raw)) {
                    if op == "push" {
                        if !self.push(&url, notes)? {
                            return Err(format!("fixture has no push control for {url}"));
                        }
                    } else if notes {
                        if op == "open" || op == "go" {
                            self.runner.host_go(&url).map_err(|e| format!("{e:?}"))?;
                        } else {
                            return Err(format!("notes has no {op} action"));
                        }
                    } else {
                        self.move_control(op, &url)?;
                    }
                }
            }
            _ => return Err(format!("unimplemented product operation {op}")),
        }
        self.frame(arrival, redo);
        Ok(())
    }
}
fn edit(runner: &mut Runner<()>, view: ViewId, value: &str) -> Result<(), String> {
    runner
        .dispatch(
            view,
            exact_engine_api::host_seams::web_runtime::WebEvent::Input(value.into()),
        )
        .map(|_| ())
        .map_err(|e| format!("{e:?}"))
}
fn press(runner: &mut Runner<()>, control: &str) -> Result<(), String> {
    let key = runner
        .kernel()
        .find_first_by_test_id(control)
        .ok_or_else(|| format!("missing {control} control"))?;
    let view = runner.kernel().node_by_key(key).unwrap().id;
    runner
        .dispatch(
            view,
            exact_engine_api::host_seams::web_runtime::WebEvent::Press,
        )
        .map_err(|e| format!("{e:?}"))?;
    Ok(())
}
pub fn subject(subject: &str) -> (exact_plan::Plan, String) {
    let plan =
        contract::compile_path(&generate::root().join(subject).join("app.contract")).unwrap();
    let manifest: Value = serde_json::from_slice(
        &std::fs::read(generate::root().join(subject).join("app.json")).unwrap(),
    )
    .unwrap();
    (
        plan,
        manifest["name"].as_str().expect("fixture title").to_owned(),
    )
}
pub fn trace(c: &Case) -> Value {
    let (plan, title) = subject(&c.subject);
    trace_plan(c, plan, title)
}
pub fn trace_plan(c: &Case, plan: exact_plan::Plan, title: String) -> Value {
    let mut entry = admission(&plan, &c.entry);
    if entry.get("refusal").is_some() {
        return json!({"name":c.name,"scenario":c,"entry":entry,"expected":[{"entry":entry,"url":c.entry}],"steps":[],"observe":c.observe});
    }
    let url = entry["url"].as_str().unwrap().to_owned();
    let kept_controls = kept_controls(&plan);
    let runner =
        Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), &url).unwrap();
    // LLP 1172.011 E3: every URL no pattern matches is answered 404, an authored not-found page included.
    if !runner.route_matches(&url) {
        entry["status"] = json!(404);
    }
    let mut t = Trace {
        runner,
        url,
        top: 0,
        visits: vec![],
        names: BTreeMap::new(),
        next: 0,
        requests: vec![],
        spent: BTreeSet::new(),
        retired: BTreeSet::new(),
        deliveries: vec![],
        frames: vec![],
        entry,
        title,
        history_position: 0,
        browser: vec![],
        missing_pushes: vec![],
        kept_controls,
    };
    t.frame(None, None);
    let initial_entry = t.entry.clone();
    let mut refusal = None;
    for step in &c.steps {
        if let Err(reason) = t.step(step, c.subject == generate::NOTES) {
            refusal = Some(reason);
            break;
        }
    }
    json!({"name":c.name,"scenario":c,"entry":initial_entry,"expected":t.frames,"steps":c.steps,"observe":c.observe,"unavailable":refusal,"missingPushes":t.missing_pushes})
}
