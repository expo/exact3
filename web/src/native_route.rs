//! A native document is proved from a cold runner, including navigation effects.
use crate::plan::Plan;
use exact_engine_api::host_seams::web_runtime::{WebEvent as Event, WebRunner as Runner};
use exact_plan::{EventKind, Opcode, RenderPolicy};
use exact_scene_schema::dom::ViewId;
use exact_scene_schema::PropId;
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
    let path = url.split_once('?').map_or(url, |(p, _)| p);
    if let Some(index) = plan.literal_route_index(path) {
        let r = &plan.routes[index];
        return r.render == RenderPolicy::Build && !plan.str(r.pattern).contains(':');
    }
    let table = plan.route_table();
    let Some(selected) = table.matches(url) else {
        return false;
    };
    plan.routes.iter().any(|r| {
        plan.str(r.name) == selected.name
            && r.render == RenderPolicy::Build
            && !plan.str(r.pattern).contains(':')
    })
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

fn visible(plan: &Plan, runner: &Runner<()>) -> Vec<ViewId> {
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
                        && runner.site_of(id).is_some_and(|(site, _)| {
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

pub(crate) fn prove(plan: &Plan, map: &contract::SourceMap, app: &Path, url: &str) -> Proof {
    prove_with_runner(plan, None, map, app, url)
}

pub(crate) fn prove_with_runner(
    plan: &Plan,
    existing_runner: Option<&Runner<()>>,
    map: &contract::SourceMap,
    app: &Path,
    url: &str,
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
    let runner = if let Some(r) = existing_runner {
        r
    } else {
        let Ok(r) = crate::projection::boot(exact_plan::Plan::clone(plan), url) else {
            return Proof::Refused(Reason::BootFailed);
        };
        owned_runner = r;
        &owned_runner
    };
    if runner.timer_due_ms().is_some() {
        let task = runner
            .tasks()
            .into_iter()
            .filter_map(|(name, due)| due.map(|ms| (ms, name)))
            .min_by(|(a, _), (b, _)| a.total_cmp(b))
            .map(|(_, name)| authored_name(&name));
        return Proof::Refused(Reason::Timer { task });
    }
    if runner.has_pending() {
        let resource = runner
            .in_flight()
            .into_iter()
            .next()
            .map(|(name, _)| authored_name(&name));
        return Proof::Refused(Reason::PendingRequest { resource });
    }
    let (mut owners, mut targets) = (BTreeSet::new(), BTreeSet::new());
    for id in visible(plan, runner) {
        let Some((site, _)) = runner.site_of(id) else {
            return Proof::Refused(Reason::UnmappedNode);
        };
        let row = plan.node(site);
        let node = runner.kernel().node(id).unwrap();
        for binding in row.bindings.iter().map(|b| plan.binding(b)) {
            if let Some(slot) = first_state_slot(plan, binding.expr) {
                return Proof::Refused(Reason::StateBinding {
                    location: node_location(site, map, app),
                    slot: authored_name(plan.str(plan.slots[slot as usize].name)),
                });
            }
            if let Some(input) = crate::url_inputs::reads(plan, binding.expr, false) {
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
    let initial = plan
        .slots
        .iter()
        .enumerate()
        .filter(|(i, _)| plan.router != Some(exact_plan::SlotsId(*i as u32)))
        .map(|(_, s)| (plan.str(s.name), runner.slot(plan.str(s.name)).cloned()))
        .collect::<Vec<_>>();
    for owner in owners {
        for target in &targets {
            let Ok(mut runner) = crate::projection::boot(exact_plan::Plan::clone(plan), url) else {
                return Proof::Refused(Reason::BootFailed);
            };
            let Some(id) = visible(plan, &runner)
                .into_iter()
                .find(|id| runner.site_of(*id).is_some_and(|(s, _)| s.0 == owner))
            else {
                return Proof::Refused(Reason::MissingOwner { node: owner });
            };
            let event = Event::Navigate(target.clone());
            if runner.dispatch(id, event).is_err() {
                return Proof::Refused(Reason::LinkFailed {
                    target: target.clone(),
                });
            }
            if !runner.take_requests().is_empty() {
                return Proof::Refused(Reason::LinkEffect {
                    target: target.clone(),
                    effect: LinkEffect::Request,
                });
            }
            if !runner.take_commands().is_empty() {
                return Proof::Refused(Reason::LinkEffect {
                    target: target.clone(),
                    effect: LinkEffect::Command,
                });
            }
            if !runner.take_store_writes().is_empty() {
                return Proof::Refused(Reason::LinkEffect {
                    target: target.clone(),
                    effect: LinkEffect::StoreWrite,
                });
            }
            if let Some((name, _)) = initial
                .iter()
                .find(|(name, value)| runner.slot(name) != value.as_ref())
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
                    match prove(plan, map, app, &record.url) {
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
        assert_eq!(prove(&plan, &map, dir.path(), "/items/1"), expected_persist);
        assert_eq!(prove(&plan, &map, dir.path(), "/"), expected_persist);
        assert!(!is_candidate(&plan, "/items/1"));
        assert!(is_candidate(&plan, "/"));

        // Without persisted slots, proof reaches route candidacy and rejects parameterized routes.
        for slot in &mut raw.slots {
            slot.persist = false;
        }
        let plain = Plan::new(&raw);
        assert_eq!(
            prove(&plain, &map, dir.path(), "/items/1"),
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
            prove(&plan, &map, dir.path(), "/"),
            Proof::Refused(Reason::Resource {
                resource: "item".into(),
            })
        );
        assert_eq!(
            prove(&plan, &map, dir.path(), "/unmatched"),
            Proof::Refused(Reason::Resource {
                resource: "item".into(),
            })
        );
        assert!(!is_candidate(&plan, "/"));
        assert!(!is_candidate(&plan, "/unmatched"));
        assert!(is_candidate(&plan, "/about"));
    }
}
