//! Build-time URL documents and declared response bytes; the runner evaluates both.
use crate::diagnostic::{refusal, STATIC};
use crate::plan::Plan;
use exact_diag::Diagnostic;
use exact_engine_api::host_seams::{web_runtime::WebRunner as Runner, Outcome, Response};
use exact_plan::{asm::Asm, BindingKind, NodesId, Stdlib};
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Snapshot {
    pub url_states: Vec<String>,
    snapshots: BTreeMap<String, String>,
    #[serde(skip)]
    replies: BTreeMap<String, Vec<u8>>,
}
impl Snapshot {
    pub fn read(
        value: Option<&serde_json::Value>,
        app: &Path,
        inputs: &mut BTreeMap<String, Vec<u8>>,
    ) -> Result<Option<Self>, Box<Diagnostic>> {
        let Some(value) = value else { return Ok(None) };
        let mut snapshot: Self =
            serde_json::from_value(value.clone()).map_err(|e| error(e.to_string()))?;
        if snapshot.url_states.is_empty() {
            return Err(error("Declare web.url_states"));
        }
        for (url, file) in &snapshot.snapshots {
            let path = app
                .join(file)
                .canonicalize()
                .map_err(|e| error(e.to_string()))?;
            if !path.starts_with(app) {
                return Err(error("Keep snapshot files inside the app"));
            }
            let bytes = std::fs::read(path).map_err(|e| error(e.to_string()))?;
            inputs.insert(file.clone(), bytes.clone());
            snapshot.replies.insert(url.clone(), bytes);
        }
        Ok(Some(snapshot))
    }
    pub fn settle(
        &self,
        runner: &mut Runner<()>,
        census: &mut crate::census::Census,
    ) -> Result<(), Box<Diagnostic>> {
        let mut answered = std::collections::BTreeSet::new();
        loop {
            let work = runner.take_requests();
            if work.is_empty() {
                break;
            }
            for out in work {
                let request = out.request;
                let body = self
                    .replies
                    .get(&request.url)
                    .filter(|_| request.method == "GET" && request.body.is_empty())
                    .ok_or_else(|| error(format!("Declare a GET snapshot for {}", request.url)))?;
                if !answered.insert(request.url.clone()) {
                    return Err(error(
                        "A snapshot request repeats; remove refresh or use request rendering",
                    ));
                }
                runner
                    .fulfill(
                        out.ticket,
                        Outcome::Response(Response {
                            status: 200,
                            headers: vec![],
                            body: body.clone(),
                        }),
                    )
                    .map_err(|e| error(format!("Snapshot settlement failed: {e:?}")))?;
                if let Some(e) = runner.land_then().error {
                    return Err(error(format!("Snapshot continuation failed: {e:?}")));
                }
            }
        }
        if !runner.failed_resources().is_empty() {
            return Err(error(format!(
                "Snapshot resources failed: {:?}",
                runner.failed_resources()
            )));
        }
        for (id, _) in runner.plan().resources.iter().enumerate() {
            if !census.development {
                census.record(format!("resource {id}"), "build");
            }
        }
        Ok(())
    }
}

// Navigation has one transition: `nav = push(nav, url)`. A link supplies its href.
pub(crate) fn navigation(plan: &Plan, site: NodesId, anchor: bool) -> bool {
    let node = plan.node(site);
    let Some(router) = plan.router else {
        return false;
    };
    if node.handlers.len != 1 {
        return false;
    }
    let handler = plan.handler(node.handlers.iter().next().unwrap());
    match handler.event {
        exact_plan::EventKind::Press if handler.args.len == 1 && anchor => {
            let Some(href) = node.bindings.iter().map(|id| plan.binding(id)).find(|b| {
                b.kind == BindingKind::Prop && b.id == exact_scene_schema::PropId::Href as u16
            }) else {
                return false;
            };
            let arg = plan.arg(handler.args.iter().next().unwrap());
            if plan.code(arg.expr) != plan.code(href.expr) {
                return false;
            }
        }
        exact_plan::EventKind::Navigate if handler.args.is_empty() => {}
        _ => return false,
    }
    let mut expected = Asm::new();
    expected
        .load_slot(router)
        .load_param(0)
        .call(Stdlib::Push)
        .store_slot(router);
    plan.code(plan.action(handler.action).body) == expected.finish()
}
fn error(message: impl Into<String>) -> Box<Diagnostic> {
    refusal(
        STATIC,
        message,
        "Declare finite web.url_states and snapshot files in app.json, or use request rendering",
    )
    .into()
}
