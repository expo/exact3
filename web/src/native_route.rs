//! A native document is proved from a cold SSR snapshot and navigate action probe.
use crate::plan::Plan;
use exact_core_engine::DevStyleSnapshot;
use exact_core_eval::{lower as lower_eval, run as eval_run, Scope, Step, Trap};
use exact_kernel::{PropId, ViewId};
use exact_plan::{EventKind, Opcode, RenderPolicy, SlotsId, StrId, Value};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Proof {
    Static,
    NotCandidate,
    Refused(Reason),
}

impl Proof {
    pub(crate) fn is_static(&self) -> bool {
        matches!(self, Self::Static)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct NodeLocation {
    pub(crate) node: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) column: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SlotReason {
    Owner,
    Persist,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LinkEffect {
    Request,
    Command,
    StoreWrite,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Reason {
    Resource {
        resource: String,
    },
    Mutation {
        mutation: String,
    },
    Slot {
        slot: String,
        why: SlotReason,
    },
    Timer {
        #[serde(skip_serializing_if = "Option::is_none")]
        task: Option<String>,
    },
    PendingRequest {
        #[serde(skip_serializing_if = "Option::is_none")]
        resource: Option<String>,
    },
    StateBinding {
        #[serde(flatten)]
        location: NodeLocation,
        slot: String,
    },
    UrlInputBinding {
        #[serde(flatten)]
        location: NodeLocation,
        input: &'static str,
    },
    Handler {
        #[serde(flatten)]
        location: NodeLocation,
        action: String,
    },
    LinkEffect {
        target: String,
        effect: LinkEffect,
    },
    LinkSlotWrite {
        target: String,
        slot: String,
    },
    LinkFailed {
        target: String,
    },
    BootFailed,
    UnmappedNode,
    MissingOwner {
        node: u32,
    },
    Unproved {
        why: &'static str,
    },
}

/// What region splitting did to each document's script: the query shells it wrote, by the
/// document each came from, and the documents left with none.
#[derive(Default)]
pub(crate) struct SplitOutcome {
    pub shells: Vec<(String, String)>,
    pub stripped: BTreeSet<String>,
    /// The cold documents that carry a region boot, whose policies are read once each is final.
    pub scripted: Vec<String>,
    pub verified_template_modules: bool,
}

pub(crate) struct RouteRecord {
    url: String,
    file: String,
    proof: Option<Proof>,
    skip_why: Option<&'static str>,
    activation_script: bool,
    shape_script: bool,
    fixed_script: bool,
}

impl RouteRecord {
    pub(crate) fn new(
        url: String,
        file: String,
        proof: Option<Proof>,
        route_draws: bool,
        window_mode: bool,
        page: &crate::projection::Page,
        has_viewport_script: bool,
    ) -> Self {
        let skip_why = proof.is_none().then_some(()).and_then(|()| {
            route_draws
                .then_some("route draws")
                .or_else(|| window_mode.then_some("window mode"))
        });
        Self {
            url,
            file,
            proof,
            skip_why,
            activation_script: !page.activation.is_empty(),
            shape_script: !page.shape_data.is_empty(),
            fixed_script: page.has_inline_script
                || !page.request_head.html.is_empty()
                || !page.scheme_head.is_empty()
                || has_viewport_script,
        }
    }
}

fn is_candidate(plan: &Plan, url: &str) -> bool {
    if plan.router.is_none() {
        return false;
    }
    let Some(selected) = plan
        .route_pattern(url)
        .or_else(|| plan.route_index().fallback())
    else {
        return false;
    };
    let row = &plan.routes[selected];
    row.render == RenderPolicy::Build
        && (!plan.str(row.pattern).contains(':') || plan.route_static_pages(row).is_some())
}

fn node_location(site: exact_plan::NodesId, map: &contract::SourceMap, app: &Path) -> NodeLocation {
    match map.node(site.0 as usize) {
        Some((path, (first, _))) => NodeLocation {
            node: site.0,
            file: path
                .strip_prefix(app)
                .ok()
                .map(|p| p.to_string_lossy().into_owned()),
            line: Some(first.line),
            column: Some(first.col),
        },
        None => NodeLocation {
            node: site.0,
            file: None,
            line: None,
            column: None,
        },
    }
}

fn authored_name(name: &str) -> String {
    name.split_once('#').map_or(name, |(name, _)| name).into()
}

fn first_state_slot(plan: &Plan, code: exact_plan::Code) -> Option<u32> {
    crate::active::access(plan, code, Opcode::LoadSlot)
        .into_iter()
        .find(|&id| plan.router != Some(exact_plan::SlotsId(id)))
}

fn visible(plan: &Plan, runner: &DevStyleSnapshot) -> Vec<ViewId> {
    let list = crate::routes::split::selected(plan)
        .then(|| crate::routes::split::cold_root(plan, runner))
        .flatten();
    let mut pending: Vec<_> = runner
        .kernel()
        .roots()
        .iter()
        .map(|&id| (id, false))
        .collect();
    let mut out = vec![];
    while let Some((id, in_list)) = pending.pop() {
        if let Some(node) = runner.kernel().node(id) {
            let in_list = in_list
                || list.as_deref().is_some_and(|key| {
                    node.props.str(PropId::NavigationKey) == Some(key)
                        && runner.view_site(id).is_some_and(|site| {
                            crate::routes::split::width(plan, site.0 as usize).is_some()
                        })
                });
            if !in_list && runner.inactive(id) {
                continue;
            }
            pending.extend(node.child_nodes().map(|n| (n.id, in_list)));
            out.push(id);
        }
    }
    out
}

fn active_timer_task(plan: &Plan, snap: &DevStyleSnapshot) -> Option<Option<String>> {
    let mut best: Option<(f64, String)> = None;
    for timer in &plan.timers {
        if timer.change {
            continue;
        }
        let gate_ok =
            timer.gate.len == 0 || matches!(snap.eval_root(timer.gate), Ok(Value::Bool(true)));
        if !gate_ok {
            continue;
        }
        let due = f64::from(timer.interval_ms);
        let name = authored_name(plan.str(timer.name));
        if best.as_ref().is_none_or(|(b, _)| due < *b) {
            best = Some((due, name));
        }
    }
    best.map(|(_, name)| Some(name))
}

struct NavigateProbe<'a> {
    plan: &'a exact_plan::Plan,
    routes: Option<&'a exact_core_route::Routes>,
    slots: Vec<Value>,
    param: Value,
    sent: bool,
    commanded: bool,
}

impl Scope for NavigateProbe<'_> {
    fn routes(&self) -> Option<&exact_core_route::Routes> {
        self.routes
    }
    fn slot(&mut self, slot: SlotsId, pc: usize) -> Result<Value, Trap> {
        self.slots
            .get(slot.0 as usize)
            .cloned()
            .ok_or(Trap::Malformed { pc })
    }
    fn store(&mut self, slot: SlotsId, value: Value, pc: usize) -> Result<(), Trap> {
        let Some(cell) = self.slots.get_mut(slot.0 as usize) else {
            return Err(Trap::WriteNotDeclared { pc, slot: slot.0 });
        };
        *cell = value;
        Ok(())
    }
    fn derive(&mut self, index: u32, pc: usize) -> Result<Value, Trap> {
        let body = self
            .plan
            .derives
            .get(index as usize)
            .ok_or(Trap::Malformed { pc })?
            .body;
        let steps = lower_eval(self.plan.code(body)).map_err(|_| Trap::Malformed { pc })?;
        eval_run(&steps, self.plan, self)
    }
    fn executable(&self, id: u32) -> Option<std::rc::Rc<[Step]>> {
        let body = self.plan.derives.get(id as usize)?.body;
        lower_eval(self.plan.code(body)).ok().map(std::rc::Rc::from)
    }
    fn cut(&self, _region: Option<u32>) -> Option<u16> {
        Some(0)
    }
    fn param(&self, index: u16, pc: usize) -> Result<Value, Trap> {
        if index == 0 {
            Ok(self.param.clone())
        } else {
            Err(Trap::BadParam { pc, index })
        }
    }
    fn send(
        &mut self,
        _index: usize,
        _source: StrId,
        _args: Vec<Value>,
        _pc: usize,
    ) -> Result<(), Trap> {
        self.sent = true;
        Ok(())
    }
    fn command(&mut self, _name: StrId, _args: Vec<Value>, _pc: usize) -> Result<(), Trap> {
        self.commanded = true;
        Ok(())
    }
}

pub(crate) fn prove(
    plan: &Plan,
    map: &contract::SourceMap,
    app: &Path,
    url: &str,
    booted: Option<&DevStyleSnapshot>,
) -> Proof {
    if plan.router.is_none() {
        return Proof::NotCandidate;
    }
    if let Some(resource) = plan.resources.first() {
        return Proof::Refused(Reason::Resource {
            resource: authored_name(plan.str(resource.name)),
        });
    }
    if let Some(mutation) = plan.mutations.first() {
        return Proof::Refused(Reason::Mutation {
            mutation: authored_name(plan.str(mutation.name)),
        });
    }
    if let Some(slot) = plan.slots.iter().find(|s| s.owner.is_some() || s.persist) {
        let why = if slot.owner.is_some() {
            SlotReason::Owner
        } else {
            SlotReason::Persist
        };
        return Proof::Refused(Reason::Slot {
            slot: authored_name(plan.str(slot.name)),
            why,
        });
    }
    if !is_candidate(plan, url) {
        return Proof::NotCandidate;
    }
    let owned_runner;
    let runner = match booted {
        Some(existing) => existing,
        None => match plan.boot(url) {
            Ok(r) => {
                owned_runner = r;
                &owned_runner
            }
            Err(_) => return Proof::Refused(Reason::BootFailed),
        },
    };
    if let Some(task) = active_timer_task(plan, &runner) {
        return Proof::Refused(Reason::Timer { task });
    }
    let (mut owners, mut targets) = (BTreeSet::new(), BTreeSet::new());
    for id in visible(plan, &runner) {
        let Some(site) = runner.view_site(id) else {
            return Proof::Refused(Reason::UnmappedNode);
        };
        let row = plan.node(site);
        let node = runner.kernel().node(id).unwrap();
        let arm = crate::projection::enclosing_arm(plan, site);
        for binding in row.bindings.iter().map(|b| plan.binding(b)) {
            if let Some(slot) = first_state_slot(plan, binding.expr) {
                return Proof::Refused(Reason::StateBinding {
                    location: node_location(site, map, app),
                    slot: authored_name(plan.str(plan.slots[slot as usize].name)),
                });
            }
            if let Some(input) = crate::url_inputs::reads_in(plan, binding.expr, arm, false) {
                return Proof::Refused(Reason::UrlInputBinding {
                    location: node_location(site, map, app),
                    input,
                });
            }
        }
        for handler in row.handlers.iter().map(|h| plan.handler(h)) {
            if handler.event == EventKind::Navigate {
                owners.insert(site.0);
            } else if !crate::snapshot::navigation(
                plan,
                site,
                node.props.str(PropId::Href).is_some(),
            ) {
                return Proof::Refused(Reason::Handler {
                    location: node_location(site, map, app),
                    action: authored_name(plan.str(plan.action(handler.action).name)),
                });
            }
        }
        if let Some(href) = node.props.str(PropId::Href) {
            let target = href.split('#').next().unwrap();
            if target.starts_with('/') && !target.starts_with("//") && target != url {
                targets.insert(target.to_string());
            }
        }
    }
    let initial_slots: Vec<Value> = plan
        .slots
        .iter()
        .map(|s| {
            runner
                .slot(plan.str(s.name))
                .cloned()
                .unwrap_or(Value::Unit)
        })
        .collect();
    let initial = plan
        .slots
        .iter()
        .enumerate()
        .filter(|(i, _)| plan.router != Some(exact_plan::SlotsId(*i as u32)))
        .map(|(i, s)| (i, plan.str(s.name), initial_slots[i].clone()))
        .collect::<Vec<_>>();
    let routes = plan.evaluation_router().ok().flatten();
    for owner in owners {
        let Some(handler) = plan
            .node(exact_plan::NodesId(owner))
            .handlers
            .iter()
            .map(|h| plan.handler(h))
            .find(|h| h.event == EventKind::Navigate)
        else {
            return Proof::Refused(Reason::MissingOwner { node: owner });
        };
        let action = plan.action(handler.action);
        let Ok(steps) = lower_eval(plan.code(action.body)) else {
            return Proof::Refused(Reason::BootFailed);
        };
        for target in &targets {
            let mut probe = NavigateProbe {
                plan,
                routes: routes.as_deref(),
                slots: initial_slots.clone(),
                param: Value::str(target),
                sent: false,
                commanded: false,
            };
            if eval_run(&steps, plan, &mut probe).is_err() {
                return Proof::Refused(Reason::LinkFailed {
                    target: target.clone(),
                });
            }
            if probe.sent {
                return Proof::Refused(Reason::LinkEffect {
                    target: target.clone(),
                    effect: LinkEffect::Request,
                });
            }
            if probe.commanded {
                return Proof::Refused(Reason::LinkEffect {
                    target: target.clone(),
                    effect: LinkEffect::Command,
                });
            }
            if let Some((_, name, _)) = initial
                .iter()
                .find(|(i, _, value)| probe.slots.get(*i) != Some(value))
            {
                return Proof::Refused(Reason::LinkSlotWrite {
                    target: target.clone(),
                    slot: authored_name(name),
                });
            }
        }
    }
    Proof::Static
}

pub(crate) fn settle_reasons(
    plan: &Plan,
    map: &contract::SourceMap,
    app: &Path,
    records: Vec<RouteRecord>,
    split: &SplitOutcome,
    tab_scripted: &BTreeSet<String>,
    literal_regions: bool,
) -> BTreeMap<String, Reason> {
    let mut reasons = BTreeMap::new();
    for record in records {
        if !is_candidate(plan, &record.url) {
            continue;
        }
        let stripped = split.stripped.contains(&record.file);
        let file_scripted = record.fixed_script
            || tab_scripted.contains(&record.file)
            || (record.activation_script && !stripped)
            || (record.shape_script && !(literal_regions && stripped));
        let mut targets = Vec::new();
        if file_scripted {
            targets.push(record.file.clone());
        }
        for (source, shell) in &split.shells {
            if *source == record.file {
                targets.push(shell.clone());
            }
        }
        if targets.is_empty() {
            continue;
        }
        let reason = match record.proof {
            Some(Proof::Refused(reason)) => reason,
            Some(Proof::Static) => Reason::Unproved {
                why: if tab_scripted.contains(&record.file) {
                    "tab keys helper script"
                } else {
                    "document helper script"
                },
            },
            Some(Proof::NotCandidate) => continue,
            None => {
                if let Some(why) = record.skip_why {
                    Reason::Unproved { why }
                } else {
                    match prove(plan, map, app, &record.url, None) {
                        Proof::Refused(reason) => reason,
                        Proof::Static => Reason::Unproved {
                            why: "scalar publisher kept script",
                        },
                        Proof::NotCandidate => continue,
                    }
                }
            }
        };
        for target in targets {
            reasons.insert(target, reason.clone());
        }
    }
    reasons
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persisted_slot_and_parameterized_build_route_report_exact_outcomes() {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("app.contract");
        std::fs::write(
            &entry,
            "routes nav\n  a \"/\" render=build\n  item \"/items/:id\"\n  notfound render=build\ncomponent Routes\n  state prefs = 0 persist\n  view\n    column\n      if top(nav).name == \"a\"\n        text \"Static\"\n      if top(nav).name == \"item\"\n        text `${prefs}`\n",
        )
        .unwrap();
        let (mut raw, map) = contract::compile_path_mapped(&entry).unwrap();
        // Parameterized route stays non-candidate even if marked RenderPolicy::Build.
        raw.routes[1].render = RenderPolicy::Build;
        let plan = Plan::new(&raw);
        let expected_persist = Proof::Refused(Reason::Slot {
            slot: "prefs".into(),
            why: SlotReason::Persist,
        });
        assert_eq!(
            prove(&plan, &map, dir.path(), "/items/1", None),
            expected_persist
        );
        assert_eq!(prove(&plan, &map, dir.path(), "/", None), expected_persist);
        assert!(!is_candidate(&plan, "/items/1"));
        assert!(is_candidate(&plan, "/"));

        // Without persisted slots, proof reaches route candidacy and rejects parameterized routes.
        for slot in &mut raw.slots {
            slot.persist = false;
        }
        let plain = Plan::new(&raw);
        assert_eq!(
            prove(&plain, &map, dir.path(), "/items/1", None),
            Proof::NotCandidate
        );
    }

    #[test]
    fn prove_checks_plan_wide_refusals_before_route_table() {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("app.contract");
        std::fs::write(
            &entry,
            "shape Item\n  title: string\nsource readItem() as shape Item\n  url \"https://example.test/item\"\nroutes nav\n  home \"/\"\n  about \"/about\" render=build\ncomponent Routes\n  resource item = readItem() when top(nav).name == \"home\" as shape Item else empty()\n  view\n    column\n      if top(nav).name == \"home\"\n        text item.title\n      if top(nav).name == \"about\"\n        text \"About\"\n",
        )
        .unwrap();
        let (raw, map) = contract::compile_path_mapped(&entry).unwrap();
        let plan = Plan::new(&raw);
        assert_eq!(
            prove(&plan, &map, dir.path(), "/", None),
            Proof::Refused(Reason::Resource {
                resource: "item".into(),
            })
        );
        assert_eq!(
            prove(&plan, &map, dir.path(), "/unmatched", None),
            Proof::Refused(Reason::Resource {
                resource: "item".into(),
            })
        );
        assert!(!is_candidate(&plan, "/"));
        assert!(!is_candidate(&plan, "/unmatched"));
        assert!(is_candidate(&plan, "/about"));
    }
}
