//! Build-time URL documents and declared response bytes; CoreEngine settles both.
use crate::diagnostic::{refusal, STATIC};
use crate::plan::Plan;
use exact_core_engine::{CoreEngine, DevStyleSnapshot, HostInputs};
use exact_diag::Diagnostic;
use exact_engine_api::{
    Engine, Measurement, Metrics, Platform, Reply, StyledPlatform, Verdict, DEFAULT_VIEWPORT,
};
use exact_plan::{asm::Asm, BindingKind, NodesId, Stdlib};
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};

struct MonospacePlatform;
impl Platform for MonospacePlatform {
    fn measure(&self, text: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: text.chars().count() as f32 * size * 0.6,
            height: size,
            baseline: size * 0.8,
        }
    }
}
impl StyledPlatform for MonospacePlatform {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        Platform::measure(self, &text, r.runs[0].style.font_size, f32::INFINITY)
    }
}

pub(crate) fn open_engine(plan: &exact_plan::Plan, url: &str) -> Result<CoreEngine, String> {
    let mut engine = CoreEngine::new_origin(
        plan.clone(),
        1,
        HostInputs {
            viewport: DEFAULT_VIEWPORT,
            platform: Box::new(MonospacePlatform),
            column: exact_kernel_style::style::metrics::column(),
        },
        false,
    )?;
    engine.open(url).map_err(|e| format!("{e:?}"))?;
    Ok(engine)
}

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
        plan: &Plan,
        url: &str,
        census: &mut crate::census::Census,
    ) -> Result<DevStyleSnapshot, Box<Diagnostic>> {
        if let Some(why) = crate::admission::auth::refusal(plan, census, false) {
            return Err(error(why));
        }
        let mut engine = open_engine(plan, url)
            .map_err(|e| error(format!("Snapshot settlement failed: {e}")))?;
        let mut answered = std::collections::BTreeSet::new();
        loop {
            let work = engine.take_work();
            if work.is_empty() {
                break;
            }
            for out in work {
                let body = self
                    .replies
                    .get(&out.url)
                    .filter(|_| out.method == "GET" && out.body.is_empty())
                    .ok_or_else(|| error(format!("Declare a GET snapshot for {}", out.url)))?;
                if !answered.insert(out.url.clone()) {
                    return Err(error(
                        "A snapshot request repeats; remove refresh or use request rendering",
                    ));
                }
                let verdict = engine.deliver(
                    &out.capability,
                    Reply::Response {
                        status: 200,
                        headers: vec![],
                        body: body.clone(),
                    },
                );
                if verdict != Verdict::Accepted {
                    return Err(error(format!("Snapshot settlement failed: {verdict:?}")));
                }
            }
        }
        let failed = engine.failed_resources();
        if !failed.is_empty() {
            return Err(error(format!("Snapshot resources failed: {failed:?}")));
        }
        for (id, _) in plan.resources.iter().enumerate() {
            if !census.development {
                census.record(format!("resource {id}"), "build");
            }
        }
        engine
            .style_snapshot()
            .map_err(|e| error(format!("Snapshot projection failed: {e}")))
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
                b.kind == BindingKind::Prop && b.id == exact_kernel_style::PropId::Href as u16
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
