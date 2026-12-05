use exact_engine_api::host_seams::web_runtime::{
    ControlValue, WebEvent as Event, WebRunner as Runner,
};
use exact_engine_api::host_seams::web_runtime::{WebDom as Kernel, WebNodeRef as NodeRef};
use exact_scene_schema::PropId;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};

#[path = "support/differential.rs"]
mod differential;
use differential::fixture_jobs;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fixture {
    id: String,
    kind: String,
    placement: String,
    gate: String,
    reader: String,
    routed: bool,
    siblings: usize,
    source: String,
    base_app: Option<String>,
}

#[derive(Deserialize)]
struct Observation {
    kind: String,
    value: Option<String>,
    checked: Option<bool>,
}

#[derive(Deserialize)]
struct Step {
    op: String,
    events: Vec<Observation>,
}

#[derive(Deserialize)]
struct Trace {
    fixture: String,
    events: Vec<Step>,
}

#[test]
#[ignore = "The hourly browser check supplies fixture sources and captured observations"]
fn control_differential_exchange() {
    let path = std::env::var_os("EXACT_CONTROL_DIFFERENTIAL_DIR").unwrap();
    let root = Path::new(&path);
    let fixtures: Vec<Fixture> =
        serde_json::from_slice(&fs::read(root.join("fixtures.json")).unwrap()).unwrap();
    if root.join("rebuild.json").exists() {
        let rebuilt: Vec<Fixture> =
            serde_json::from_slice(&fs::read(root.join("rebuild.json")).unwrap()).unwrap();
        publish(root, &rebuilt);
    } else if root.join("traces.json").exists() {
        let plans: BTreeMap<_, _> = fixtures
            .iter()
            .map(|f| (f.id.as_str(), contract::compile(&f.source).unwrap()))
            .collect();
        let by_id: BTreeMap<_, _> = fixtures.iter().map(|f| (f.id.as_str(), f)).collect();
        let traces: Vec<Trace> =
            serde_json::from_slice(&fs::read(root.join("traces.json")).unwrap()).unwrap();
        let answers = fixture_jobs(&traces, |t| {
            let f = by_id[t.fixture.as_str()];
            let mut model = Model::new(f, plans[t.fixture.as_str()].clone());
            let mut frames = vec![model.snapshot()];
            if f.placement == "virtual" {
                frames[0]["initial window band"] = json!(true);
            }
            for step in &t.events {
                let offer = (f.placement == "virtual"
                    && matches!(step.op.as_str(), "input" | "change"))
                .then(|| {
                    if node(model.runner.kernel(), "target").is_none() {
                        "absent"
                    } else if f.kind == "text" && f.reader == "none" {
                        "readonly"
                    } else {
                        "sent"
                    }
                });
                model.step(step);
                let mut frame = model.snapshot();
                if let Some(offer) = offer {
                    frame["input offer"] = json!(offer);
                }
                frames.push(frame);
            }
            frames
        });
        fs::write(
            root.join("answers.json"),
            serde_json::to_vec(&answers).unwrap(),
        )
        .unwrap();
    } else {
        publish(root, &fixtures);
    }
}

fn publish(root: &Path, fixtures: &[Fixture]) {
    let results = fixture_jobs(fixtures, |f| {
        let modes = ["release", "development"];
        let Some(base) = &f.base_app else {
            return differential::publish(root, &f.id, &f.source, [], &modes);
        };
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(base);
        let app = root.join("apps").join(&f.id);
        copy_app(&base, &app);
        fs::write(app.join("app.contract"), &f.source).unwrap();
        modes
            .iter()
            .map(|mode| {
                let result = exact_static_web::build(&exact_static_web::Build {
                    app: app.clone(),
                    out: root.join("sites").join(&f.id).join(mode),
                    development: *mode == "development",
                    fragment: None,
                });
                (result.exit_code != 0).then(|| format!("{}/{mode}: {:?}", f.id, result.findings))
            })
            .collect()
    });
    let refused: Vec<_> = results.into_iter().flatten().flatten().collect();
    let total = fixtures.len() * 2;
    println!(
        "{}/{total} fixture publications accepted",
        total - refused.len()
    );
    let receipt = root.join("publication-refusals.json");
    if receipt.is_file() {
        fs::write(receipt, serde_json::to_vec(&refused).unwrap()).unwrap();
    } else {
        assert!(refused.is_empty(), "{}", refused.join("\n"));
    }
}

fn copy_app(source: &Path, out: &Path) {
    fs::create_dir_all(out).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target = out.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_app(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn node<'a>(kernel: &'a Kernel, test_id: &str) -> Option<NodeRef<'a>> {
    kernel.node_by_key(kernel.find_first_by_test_id(test_id)?)
}

struct Model<'a> {
    fixture: &'a Fixture,
    runner: Runner<()>,
    observation: Option<ControlValue>,
    ended: bool,
    native: Option<ControlValue>,
    turns: usize,
    reads: usize,
    url: String,
    visit: u64,
}

impl<'a> Model<'a> {
    fn new(fixture: &'a Fixture, plan: exact_plan::Plan) -> Self {
        let links = RunnerLinks {
            router: Some(exact_engine_api::host_seams::web_runtime::checked_router),
            ..RunnerLinks::ALL
        };
        let runner = Runner::boot_with_delivery_linked(
            links,
            plan,
            (),
            Kernel::with_monospace(),
            None,
            vec![],
            Default::default(),
            Default::default(),
            "/",
        )
        .unwrap();
        let mut model = Self {
            fixture,
            runner,
            observation: None,
            ended: false,
            native: None,
            turns: 0,
            reads: 0,
            url: "/".into(),
            visit: 0,
        };
        model.read_route();
        model
    }

    fn read_route(&mut self) {
        if let Some(route) = self.runner.take_router_change() {
            self.visit = route.top;
            self.url = route.location();
        }
    }

    fn step(&mut self, step: &Step) {
        for e in &step.events {
            match e.kind.as_str() {
                "blur" => self.observation = None,
                "gesture" => self.ended = false,
                "abort" if matches!(self.fixture.reader.as_str(), "change" | "both") => {
                    self.ended |= self.observation.take().is_some();
                    self.native = None;
                }
                "abort" => {}
                "input" | "change" => self.observe(e),
                "write" | "bump" | "refuse" | "toggle" if e.kind != step.op => self.press(&e.kind),
                "write" | "bump" | "refuse" | "toggle" | "away" => {}
                other => panic!("unknown observation {other}"),
            }
        }
        match step.op.as_str() {
            "write" | "bump" | "refuse" | "toggle" => self.press(&step.op),
            "away" if self.fixture.routed && self.url == "/" => {
                self.runner.host_go("/away").unwrap().unwrap();
                self.route_commit();
            }
            "back" if self.fixture.routed && self.url == "/away" => {
                self.runner.host_back(self.visit).unwrap().unwrap();
                self.route_commit();
            }
            _ => {}
        }
    }

    fn route_commit(&mut self) {
        self.read_route();
        self.observation = None;
        self.ended = false;
        self.native = None;
    }

    fn press(&mut self, kind: &str) {
        let id = node(self.runner.kernel(), kind).unwrap().id;
        self.turns += 1;
        // A change reader still owns the offered value until delivery or a different model value.
        let pending_change = self.fixture.reader == "change" && self.native.is_some();
        let previous = pending_change.then(|| self.slot("value"));
        let accepted = self.runner.dispatch(id, Event::Press).is_ok();
        assert_eq!(accepted, kind != "refuse", "{kind}");
        if accepted && previous.is_none_or(|value| value != self.slot("value")) {
            self.native = None;
        }
        if node(self.runner.kernel(), "target").is_none() {
            self.observation = None;
            self.ended = false;
            self.native = None;
        }
    }

    fn observe(&mut self, e: &Observation) {
        let input = e.kind == "input";
        let f = self.fixture;
        let Some(target) = node(self.runner.kernel(), "target") else {
            return;
        };
        if f.gate != "open" || (!input && self.ended) {
            return;
        }
        if input {
            self.ended = false;
        }
        let raw = if let Some(checked) = e.checked {
            ControlValue::Checked(checked)
        } else {
            ControlValue::Text(e.value.clone().unwrap())
        };
        if f.reader == "none" {
            // Hook pages settle unread discrete edits at input (D5).
            if input && f.kind == "text" {
                self.native = Some(raw);
            }
            return;
        }
        let id = target.id;
        let discrete = f.kind != "text";
        let handler = f.reader == "both" || f.reader == e.kind;
        if discrete {
            if input || (handler && self.observation.is_none()) {
                self.reads += 1;
                self.observation = Some(raw.clone());
            }
        } else if handler {
            self.reads += 1;
        }
        if handler {
            let raw = self.observation.as_ref().unwrap_or(&raw).clone();
            let event = if input {
                Event::Input(raw)
            } else {
                Event::Change(raw)
            };
            // The runner validates and sanitizes the payload before dispatch.
            // An invalid choice never enters an action.
            let result = self.runner.dispatch(id, event);
            if !matches!(
                result,
                Err(exact_engine_api::host_seams::web_runtime::WebError::InvalidValue { .. })
            ) {
                self.turns += 1;
            }
            self.native = None;
        } else if input {
            self.native = Some(raw);
        }
        if !input {
            self.observation = None;
        }
    }

    fn slot(&self, name: &str) -> Value {
        match self.runner.slot(name).unwrap() {
            exact_plan::Value::Bool(v) => json!(v),
            exact_plan::Value::Number(v) => json!(v),
            value if value.as_str().is_some() => json!(value.as_str()),
            value => panic!("fixture slot {name} is not scalar: {value:?}"),
        }
    }

    fn snapshot(&self) -> Value {
        let kernel = self.runner.kernel();
        let target = node(kernel, "target");
        let (mut value, mut checked) = (Value::Null, Value::Null);
        if let Some(n) = target.as_ref() {
            match self.fixture.kind.as_str() {
                "checkbox" | "switch" => {
                    value = json!("on");
                    checked = json!(n.props.bool(PropId::Checked).unwrap());
                }
                "range" => value = json!(n.props.str(PropId::Value).unwrap()),
                "select" => {
                    value = json!(kernel
                        .select_chosen(n.id)
                        .map_or_else(String::new, |c| c.value));
                }
                "text" => value = json!(n.props.str(PropId::Value).unwrap_or("")),
                other => panic!("unknown control {other}"),
            }
            match &self.native {
                Some(ControlValue::Checked(v)) => checked = json!(v),
                Some(ControlValue::Text(v)) if self.fixture.kind == "range" => {
                    value = json!(v.parse::<f64>().unwrap());
                }
                Some(ControlValue::Text(v)) => value = json!(v),
                _ => {}
            }
        }
        let text = |id| node(kernel, id).and_then(|n| n.props.str(PropId::Text));
        let accepted = self.slot("value");
        let siblings: Vec<_> = (0..self.fixture.siblings)
            .filter_map(|i| node(kernel, &format!("constant-{i}")))
            .map(|n| n.props.bool(PropId::Checked).unwrap())
            .collect();
        json!({
            "accepted": accepted, "accepted text": text("accepted"), "bound text": text("bound"),
            "count text": text("count"), "seen text": text("seen"), "constant siblings": siblings,
            "checked": checked, "value": value, "route": self.url,
            "turns": self.turns, "reads": self.reads,
            "rebuild": self.native.is_none().then(|| json!({
                "value": self.slot("value"), "seen": self.slot("seen"),
                "count": self.slot("count"), "shown": self.slot("shown"),
            })),
        })
    }
}
