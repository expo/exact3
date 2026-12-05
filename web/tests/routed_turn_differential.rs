//! The browser supplies host inputs. The runner owns accepted turns and projections.

use exact_engine_api::host_seams::web_runtime::{WebDom as Kernel, WebNodeRef as NodeRef};
use exact_engine_api::host_seams::{
    web_runtime::{ControlValue, WebEvent as Event, WebRunner as Runner},
    Outcome, Response, Viewport,
};
use exact_scene_schema::{controls::ControlKind, NodeType, PropId};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};

#[allow(dead_code)]
#[path = "support/differential.rs"]
mod differential;
use differential::fixture_jobs;

#[derive(Deserialize)]
struct Batch {
    fixtures: Vec<Fixture>,
    #[serde(default)]
    journeys: Vec<Journey>,
    reply: Value,
    width: f64,
    height: f64,
}

#[derive(Deserialize)]
struct Fixture {
    id: String,
    source: String,
    entries: Vec<String>,
    #[serde(default)]
    release_only: bool,
    #[serde(default)]
    discover_home: bool,
    #[serde(default)]
    entry_policy: EntryPolicy,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum EntryPolicy {
    #[default]
    Automatic,
    Deferred,
    Full,
}

#[derive(Deserialize)]
struct Journey {
    fixture: String,
    entry: String,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
enum Step {
    Press { id: String },
    Type,
    BrowserBack { target: Option<String> },
    BrowserForward { target: Option<String> },
    Finish,
    Reload,
}

#[test]
#[ignore = "driven by the routed-turn browser differential"]
fn routed_turn_batch() {
    let root = std::env::var_os("EXACT_ROUTED_TURN_DIR").unwrap();
    let root = Path::new(&root);
    let batch: Batch = serde_json::from_slice(&fs::read(root.join("batch.json")).unwrap()).unwrap();
    if batch.journeys.is_empty() {
        publish(root, &batch.fixtures);
        let discoveries: BTreeMap<_, _> = batch
            .fixtures
            .iter()
            .filter(|f| f.discover_home)
            .map(|fixture| (fixture.id.as_str(), home_actions(fixture)))
            .collect();
        if !discoveries.is_empty() {
            fs::write(
                root.join("home-actions.json"),
                serde_json::to_vec(&discoveries).unwrap(),
            )
            .unwrap();
        }
        return;
    }
    let plans: BTreeMap<_, _> = batch
        .fixtures
        .iter()
        .map(|fixture| {
            let plan = contract::compile(&fixture.source)
                .unwrap_or_else(|error| panic!("{}: {error:?}", fixture.id));
            (fixture.id.as_str(), plan)
        })
        .collect();
    let viewport = Viewport {
        width: batch.width,
        height: batch.height,
        ..Viewport::default()
    };
    let reply = serde_json::to_vec(&batch.reply).unwrap();
    let answers = fixture_jobs(&batch.journeys, |journey| {
        replay(&plans[&journey.fixture.as_str()], journey, viewport, &reply)
    });
    fs::write(
        root.join("answers.json"),
        serde_json::to_vec(&answers).unwrap(),
    )
    .unwrap();
}

fn publish(root: &Path, fixtures: &[Fixture]) {
    let results = fixture_jobs(fixtures, |f| {
        let modes = if f.release_only {
            &["release"][..]
        } else {
            &["release", "development"][..]
        };
        let cold_entries = match f.entry_policy {
            EntryPolicy::Automatic => exact_static_web::ColdEntries::Automatic,
            EntryPolicy::Deferred => exact_static_web::ColdEntries::CompareDeferred,
            EntryPolicy::Full => exact_static_web::ColdEntries::Full,
        };
        differential::publish_with_cold_entries(
            root,
            &f.id,
            &f.source,
            [("web_entries", json!(f.entries))],
            modes,
            cold_entries,
        )
    });
    let failures: Vec<_> = results.into_iter().flatten().flatten().collect();
    let total: usize = fixtures
        .iter()
        .map(|f| if f.release_only { 1 } else { 2 })
        .sum();
    println!(
        "{}/{total} routed-turn publications accepted",
        total - failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn boot(
    plan: &exact_plan::Plan,
    viewport: Viewport,
    url: &str,
    carried: Option<&exact_engine_api::host_seams::web_runtime::Carried>,
) -> Runner<()> {
    Runner::boot_with_delivery_linked(
        RunnerLinks {
            router: Some(exact_engine_api::host_seams::web_runtime::checked_router),
            ..RunnerLinks::ALL
        },
        plan.clone(),
        (),
        Kernel::with_monospace(),
        carried,
        vec![],
        Default::default(),
        viewport,
        url,
    )
    .unwrap_or_else(|error| panic!("{url}: {error:?}"))
}

fn visible<'a>(runner: &'a Runner<()>, test_id: &str) -> Option<NodeRef<'a>> {
    runner
        .kernel()
        .find_by_test_id(test_id)
        .into_iter()
        .filter_map(|key| runner.kernel().node_by_key(key))
        .find(|node| !runner.inactive(node.id))
}

fn home_actions(fixture: &Fixture) -> Value {
    fn walk(runner: &Runner<()>, node: NodeRef<'_>, members: &mut Vec<String>) {
        if runner.inactive(node.id) {
            return;
        }
        if runner
            .handlers_of(node.id)
            .contains(&exact_plan::EventKind::Press)
        {
            members.push(
                node.props
                    .str(PropId::TestId)
                    .expect("Give each home action a test id")
                    .into(),
            );
        }
        for child in node.child_nodes() {
            walk(runner, child, members);
        }
    }
    let plan = contract::compile(&fixture.source).unwrap();
    let runner = boot(&plan, Viewport::default(), "/", None);
    let kernel = runner.kernel();
    let mut members = vec![];
    for root in kernel.roots() {
        walk(&runner, kernel.node(root).unwrap(), &mut members);
    }
    let opens: Vec<_> = members
        .iter()
        .filter(|id| {
            let mut trial = boot(&plan, Viewport::default(), "/", None);
            trial.take_router_change();
            let target = visible(&trial, id).unwrap().id;
            if trial.dispatch(target, Event::Press).is_err() {
                return false;
            }
            trial
                .take_router_change()
                .is_some_and(|change| !change.url.eq("/") && fixture.entries.contains(&change.url))
        })
        .collect();
    assert!(
        !opens.is_empty(),
        "{}: no home action opens a reachable destination",
        fixture.id
    );
    json!({"members":members,"opens":opens})
}

fn replay(
    plan: &exact_plan::Plan,
    journey: &Journey,
    viewport: Viewport,
    reply: &[u8],
) -> Vec<Value> {
    let mut runner = boot(plan, viewport, &journey.entry, None);
    let route = exact_engine_api::host_seams::web_runtime::checked_router(plan)
        .unwrap()
        .unwrap();
    let mut requests = Vec::new();
    let mut asked = 0;
    let mut committed = 0;
    let mut frames = Vec::new();

    for step in std::iter::once(None).chain(journey.steps.iter().map(Some)) {
        let before = route.read(runner.slot("nav").unwrap()).unwrap();
        let top = exact_route::top(&before).unwrap();
        let mut input = None;
        let mut offered = None;
        let mut delivered = None;
        let mut reload = false;
        let result = match step {
            Some(Step::Press { id }) => visible(&runner, id).map(|node| node.id).map(|view| {
                input = Some(id.as_str());
                runner.dispatch(view, Event::Press).map(Some)
            }),
            Some(Step::Type) => visible(&runner, "search")
                .map(|node| {
                    (
                        node.id,
                        format!("{}x", node.props.str(PropId::Value).unwrap_or("")),
                    )
                })
                .map(|(view, value)| {
                    input = Some("type");
                    offered = Some(value.clone());
                    runner
                        .dispatch(view, Event::Input(ControlValue::Text(value)))
                        .map(Some)
                }),
            Some(Step::BrowserBack { target }) => {
                input = Some("browser-back");
                match (target.as_deref(), runner.location_behind()) {
                    (None, _) => None,
                    (Some(target), Some(behind)) if target == behind => {
                        Some(runner.host_back(top.id))
                    }
                    (Some(target), _) => Some(runner.host_go(target)),
                }
            }
            Some(Step::BrowserForward { target }) => target.as_ref().map(|target| {
                input = Some("browser-forward");
                if runner.location_ahead().as_ref() == Some(target) {
                    let root = runner.roots()[0];
                    runner.host_forward(root)
                } else {
                    runner.host_go(target)
                }
            }),
            Some(Step::Finish) if !requests.is_empty() => {
                let ticket = requests.remove(0);
                input = Some("finish");
                let held = runner.holds(ticket);
                delivered = Some(held);
                Some(runner.fulfill(
                    ticket,
                    Outcome::Response(Response {
                        status: 200,
                        headers: vec![],
                        body: reply.to_vec(),
                    }),
                ))
            }
            Some(Step::Reload) => {
                let carried = exact_engine_api::host_seams::web_runtime::Carried {
                    router: runner.carry().router,
                    ..Default::default()
                };
                runner = boot(plan, viewport, &top.location(), Some(&carried));
                requests.clear();
                reload = true;
                None
            }
            _ => None,
        };
        let accepted = result.as_ref().map(Result::is_ok);
        if matches!(result, Some(Ok(Some(_)))) {
            committed += 1;
        }
        for request in runner.take_requests() {
            requests.push(request.ticket);
            asked += 1;
        }
        let router = route.read(runner.slot("nav").unwrap()).unwrap();
        let mut frame = snapshot(&runner, &router);
        let transition = frames.last().is_some_and(|previous: &Value| {
            previous["url"] != frame["url"] || previous["state"] != frame["state"]
        });
        frame["transition"] = json!(transition);
        frame["turn"] = json!(input);
        frame["accepted"] = json!(accepted);
        frame["offered"] = json!(offered);
        frame["delivered"] = json!(delivered);
        frame["work"] = json!(asked);
        frame["commits"] = json!(committed);
        frame["reloaded"] = json!(reload);
        for command in runner.take_commands() {
            if command.name == "showModal"
                && command.args.first().and_then(|value| value.as_str()) == Some("visit-target")
                && visible(&runner, "visit-field")
                    .is_some_and(|node| node.props.bool(PropId::Autofocus) == Some(true))
            {
                frame["focus"] = json!("visit-field");
            }
        }
        frames.push(frame);
    }
    frames
}

fn scalar(value: &exact_plan::Value) -> Value {
    match value {
        exact_plan::Value::Bool(value) => json!(value),
        exact_plan::Value::Number(value) => json!(value),
        value => json!(value.as_str().expect("fixture state is scalar")),
    }
}

fn snapshot(runner: &Runner<()>, router: &exact_route::Router) -> Value {
    let mut dom = Projection::default();
    for root in runner.kernel().roots() {
        dom.read(runner, runner.kernel().node(root).unwrap(), None);
    }
    let mut state = BTreeMap::new();
    for name in ["cart", "query", "readKey", "choice", "dropped"] {
        if let Some(value) = runner.slot(name) {
            state.insert(name, scalar(value));
        }
    }
    if let Some(value) = dom.nodes.get("state-own") {
        state.insert(
            "own",
            json!(value["text"].as_str().unwrap().parse::<u64>().unwrap()),
        );
    }
    let top = exact_route::top(router).unwrap();
    let stacks: Vec<_> = router
        .tabs
        .iter()
        .map(|tab| {
            let entries: Vec<_> = tab
                .stack
                .iter()
                .map(|e| {
                    json!([
                        e.id,
                        e.name,
                        e.url,
                        e.tab,
                        e.params
                            .iter()
                            .map(|(_, value)| value)
                            .filter(|value| !value.is_empty())
                            .collect::<Vec<_>>(),
                        e.fragment
                    ])
                })
                .collect();
            json!([tab.name, entries])
        })
        .collect();
    json!({
        "url":top.location(), "router": {"tab":router.tab,"tabs":stacks,"next":router.next},
        "nodes":dom.nodes, "state":state,"lists":dom.lists,"sections":dom.sections,"mounted":dom.mounted,
        "visibleVisits":dom.visible_visits,
        "answerReady": runner.carry().resources.iter().any(|(name, ..)| name == "answers"),
    })
}

#[derive(Default)]
struct Projection {
    nodes: BTreeMap<String, Value>,
    lists: BTreeMap<String, Vec<String>>,
    sections: BTreeMap<String, Vec<String>>,
    mounted: Vec<String>,
    visible_visits: Vec<String>,
}

impl Projection {
    fn read<'a>(&mut self, runner: &Runner<()>, node: NodeRef<'a>, mut group: Option<&'a str>) {
        let props = node.props;
        let id = props.str(PropId::TestId);
        let visit = id
            .filter(|id| id.starts_with("visit-") && !matches!(*id, "visit-label" | "visit-field"));
        if let Some(id) = visit {
            self.mounted.push(id.into());
        }
        if props.str(PropId::NavigationKey).is_some() && runner.inactive(node.id) {
            return;
        }
        if let Some(id) = visit {
            self.visible_visits.push(id.into());
        }
        if let Some(id) = id {
            if id.starts_with("list-") {
                self.lists.entry(id.into()).or_default();
                group = Some(id);
            } else if id.starts_with("section-") {
                self.sections.entry(id.into()).or_default();
                group = Some(id);
            } else if let Some(group) = group {
                self.lists
                    .get_mut(group)
                    .or_else(|| self.sections.get_mut(group))
                    .unwrap()
                    .push(id.into());
            }
            if id == "visit-field" {
                return;
            }
            let mut facts = BTreeMap::new();
            if let Some(text) = props.str(PropId::Text) {
                facts.insert("text", json!(text));
            } else if node.node_type == NodeType::Pressable
                || ControlKind::of(node.node_type, props) == Some(ControlKind::Button)
            {
                let label: String = node
                    .child_nodes()
                    .filter_map(|child| child.props.str(PropId::Text))
                    .collect();
                facts.insert("text", json!(label));
            } else if node.node_type == NodeType::Text {
                facts.insert("text", json!(""));
            }
            if let Some(value) = props.str(PropId::AccessibilityLabel) {
                facts.insert("aria-label", json!(value));
            }
            if let Some(value) = props.bool(PropId::AccessibilitySelected) {
                facts.insert("aria-selected", json!(value));
            }
            if id == "choice" {
                let value = runner
                    .kernel()
                    .select_chosen(node.id)
                    .map_or_else(String::new, |choice| choice.value);
                facts.insert("value", json!(value));
                facts.insert(
                    "options",
                    json!(node
                        .child_nodes()
                        .map(|child| child.props.str(PropId::Value))
                        .collect::<Vec<_>>()),
                );
            }
            if id == "search" {
                facts.insert("value", json!(props.str(PropId::Value).unwrap_or("")));
            }
            if id.starts_with("state-") || !facts.is_empty() {
                self.nodes.insert(id.into(), json!(facts));
            }
        }
        for child in node.child_nodes() {
            self.read(runner, child, group);
        }
    }
}
