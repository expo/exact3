use super::saves_product::{self, Scenario};
use exact_kernel::{Kernel, PropId};
use exact_runner::{FailureKind, Outcome, Response, Runner, Value};
use serde_json::{json, Value as Json};
use std::collections::{BTreeMap, BTreeSet};

#[allow(dead_code)]
pub fn blocking(s: &Scenario) -> bool {
    // Closed blocking rule: every named widening fixture, and the default history
    // in all legal modes/continuations. All other Cartesian rows run hourly.
    (s.case.is_empty()
        && s.mode == "parallel"
        && s.bound == 65
        && !s.separate
        && s.hide
        && s.refresh == 0
        && s.input == 0)
        || (!s.case.is_empty()
            && (!s.automatic
                || ["then-state", "queue-batch", "refresh-recovery"].contains(&s.case.as_str())))
        || (s.case.is_empty()
            && !s.trap
            && !s.reverse
            && s.outcomes == [200, 200]
            && !s.assign
            && !s.deferred
            && !s.gap
            && s.count == 1
            && s.sends == 1
            && s.bound == 0
            && s.refresh == 0
            && s.input == 0
            && !s.hide)
}

pub fn plan(s: &Scenario) -> exact_plan::Plan {
    compiled(s).unwrap()
}
pub fn compiled(s: &Scenario) -> Result<exact_plan::Plan, contract::CompileError> {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("app.contract");
    std::fs::write(&path, saves_product::source(s)).unwrap();
    contract::compile_path(&path)
}
pub fn reply(outcome: u16, list: bool, ticket: u64) -> Json {
    if [0, 1, 2].contains(&outcome) {
        return json!({"kind":match outcome {1=>"Timeout",2=>"Refused",_=>"Network"},"message":"scheduled failure"});
    }
    json!({"status":outcome,"body":if outcome == 200 || outcome == 201 || outcome==297 {
        if list {if outcome==297 {json!([{"id":"a","title":"First"},{"id":"a","title":"Second"}]).to_string()} else {json!([{"id":"a","title":format!("Saved {ticket}")}]).to_string()}}
        else {json!({"id":"a","title":format!("Saved {ticket}")}).to_string()}
    } else if outcome==204 {"".into()} else if outcome==298 {"{}".into()} else if outcome==299 {"not JSON".into()} else if outcome==290 {"[".into()} else if outcome==291 {"{".into()} else if outcome==292 {"word".into()} else if outcome==293 {"{}x".into()} else if outcome==294 || outcome==295 {"[]".into()} else {"unavailable".into()}})
}
struct Trace {
    runner: Runner<()>,
    issued: Vec<Json>,
    spent: BTreeSet<u64>,
    cancelled: BTreeSet<u64>,
    steps: Vec<Json>,
    frames: Vec<Json>,
    ids: Vec<String>,
    input: String,
    selection: Json,
    focus: Option<String>,
    hidden: bool,
    marked: Option<String>,
    automatic: bool,
}
impl Trace {
    fn frame(&mut self, verdict: &str, delivery: Option<Json>) {
        if self.automatic && !self.hidden {
            let _ = self.runner.land_then();
        }
        let work: Vec<_> = self
            .runner
            .take_requests()
            .into_iter()
            .map(|w| {
                json!({
            "ticket":w.ticket,"method":w.request.method,"url":w.request.url,
            "headers":w.request.headers,"body":String::from_utf8(w.request.body).unwrap(),
            "forced":w.forced})
            })
            .collect();
        self.issued.extend(work.clone());
        let mut cancelled = vec![];
        for work in &self.issued {
            let ticket = work["ticket"].as_u64().unwrap();
            if !self.spent.contains(&ticket)
                && !self.cancelled.contains(&ticket)
                && (self.hidden || !self.runner.holds(ticket))
            {
                self.cancelled.insert(ticket);
                cancelled.push(ticket);
            }
        }
        let mut deliveries: Vec<_> = delivery.into_iter().collect();
        deliveries.extend(cancelled.iter().map(
            |t| json!({"ticket":t,"verdict":if self.hidden {"OwnerGone"} else {"Cancelled"}}),
        ));
        let mut texts = BTreeMap::new();
        for id in &self.ids {
            let key = self
                .runner
                .kernel()
                .find_first_by_test_id(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            fn text(kernel: &Kernel, key: u32) -> String {
                let n = kernel.node(key).unwrap();
                let mut out = n.props.str(PropId::Text).unwrap_or("").to_owned();
                for child in n.children() {
                    out.push_str(&text(kernel, child));
                }
                out
            }
            texts.insert(
                id.clone(),
                text(
                    self.runner.kernel(),
                    self.runner.kernel().node_by_key(key).unwrap().id,
                ),
            );
        }
        // JSON syntax diagnostics compare the portable class until the engine
        // exposes the same parser-independent message as the mutation page.
        for (_, value) in texts.iter_mut().filter(|(id, _)| id.ends_with("message")) {
            if let Some((source, _)) = value.split_once(": the reply is not JSON: ") {
                *value = format!("{source}: invalid JSON");
            }
        }
        fn rows(kernel: &Kernel, id: u32, out: &mut BTreeMap<String, String>) {
            let n = kernel.node(id).unwrap();
            if let Some(id) = n
                .props
                .str(PropId::TestId)
                .filter(|id| id.starts_with("row-"))
            {
                out.insert(id.into(), n.props.str(PropId::Text).unwrap().into());
            }
            for child in n.children() {
                rows(kernel, child, out);
            }
        }
        for root in self.runner.kernel().roots() {
            rows(self.runner.kernel(), root, &mut texts);
        }
        // Selection and focus are platform facts: the schedule owns them; the
        // runner's bound input value is read independently from its kernel.
        let input_key = self.runner.kernel().find_first_by_test_id("title").unwrap();
        let value = self
            .runner
            .kernel()
            .node_by_key(input_key)
            .unwrap()
            .props
            .str(PropId::Value)
            .unwrap();
        assert_eq!(value, self.input);
        self.frames.push(json!({"verdict":verdict,"released":work,"cancelled":cancelled,
            "deliveries":deliveries,"texts":texts,"input":{"value":self.marked.as_deref().unwrap_or(value),"selection":self.selection},
            "focus":self.focus}));
    }
    fn act(&mut self, name: &str) {
        let verdict = if self.runner.act(name, vec![]).is_ok() {
            "Accepted"
        } else {
            "CommitRefused"
        };
        let key = self.runner.kernel().find_first_by_test_id("title").unwrap();
        let value = self
            .runner
            .kernel()
            .node_by_key(key)
            .unwrap()
            .props
            .str(PropId::Value)
            .unwrap()
            .to_owned();
        if value != self.input {
            let end = value.encode_utf16().count();
            self.input = value;
            self.selection = json!([end, end, "none"]);
        }
        self.steps
            .push(json!({"action":"press","id":match name {"assign0"=>"assign",_=>name}}));
        self.frame(verdict, None);
    }
    fn edit(&mut self, value: &str, selection: [usize; 2]) {
        self.runner.act("edit", vec![Value::str(value)]).unwrap();
        let key = self.runner.kernel().find_first_by_test_id("title").unwrap();
        self.input = self
            .runner
            .kernel()
            .node_by_key(key)
            .unwrap()
            .props
            .str(PropId::Value)
            .unwrap()
            .into();
        self.selection = if self.input == value {
            json!([
                selection[0],
                selection[1],
                if selection[0] == selection[1] {
                    "forward"
                } else {
                    "backward"
                }
            ])
        } else {
            let n = self.input.encode_utf16().count();
            json!([n, n, "none"])
        };
        self.focus = Some("title".into());
        self.steps
            .push(json!({"action":"input","value":value,"selection":[selection[0],selection[1],"backward"]}));
        self.frame("Accepted", None);
    }
    fn deliver(&mut self, index: usize, outcome: u16) {
        let w = &self.issued[index];
        let ticket = w["ticket"].as_u64().unwrap();
        let body = reply(outcome, w["method"] == "GET", ticket);
        let held = !self.hidden && self.runner.holds(ticket);
        let verdict = if self.hidden {
            "OwnerGone"
        } else if !held {
            if self.spent.contains(&ticket) {
                "Consumed"
            } else {
                "Cancelled"
            }
        } else {
            self.spent.insert(ticket);
            let outcome = if outcome <= 2 {
                Outcome::Failed {
                    kind: match outcome {
                        1 => FailureKind::Timeout,
                        2 => FailureKind::Refused,
                        _ => FailureKind::Network,
                    },
                    message: "scheduled failure".into(),
                }
            } else {
                Outcome::Response(Response {
                    status: outcome,
                    headers: vec![],
                    body: body["body"].as_str().unwrap().as_bytes().to_vec(),
                })
            };
            // An automatic host advances as the reply lands, as the engine's
            // `deliver` does: a `then` it refuses is the delivery's verdict.
            let mut refusal = None;
            match self
                .runner
                .fulfill_reporting_refusal(ticket, outcome, &mut refusal)
            {
                Ok(_)
                    if (self.automatic && self.runner.land_then().error.is_some())
                        || refusal.is_some() =>
                {
                    "CommitRefused"
                }
                Ok(_) => "Accepted",
                Err(_) => "CommitRefused",
            }
        };
        self.steps
            .push(json!({"action":"reply","ticket":index,"reply":body}));
        self.frame(verdict, Some(json!({"ticket":ticket,"verdict":verdict})));
    }
    fn land(&mut self) {
        if self.automatic {
            return;
        }
        let verdict = if !self.hidden && self.runner.land_then().error.is_some() {
            "CommitRefused"
        } else {
            "Accepted"
        };
        self.steps.push(json!({"action":"land"}));
        self.frame(verdict, None);
    }
    fn latest(&self, method: &str) -> Option<usize> {
        self.issued
            .iter()
            .enumerate()
            .rev()
            .find(|(_, w)| {
                w["method"] == method && self.runner.holds(w["ticket"].as_u64().unwrap())
            })
            .map(|(i, _)| i)
    }
}
pub fn trace(s: &Scenario) -> Json {
    trace_with_plan(s, plan(s))
}
pub fn trace_with_plan(s: &Scenario, plan: exact_plan::Plan) -> Json {
    let runner = Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
    let mut ids: Vec<_> = [
        "heading",
        "help",
        "save-label",
        "assign-label",
        "landed",
        "count",
        "pending",
        "failed",
        "error",
        "list",
        "message",
        "reason",
        "captured",
        "writes",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    for i in
        0..if ["head-refused", "clock", "send-order", "derive-stall"].contains(&s.case.as_str()) {
            2
        } else {
            s.count
        }
    {
        for suffix in ["pending", "failed", "error", "message", "reason", "value"] {
            ids.push(format!("saved{i}-{suffix}"));
        }
    }
    if s.hide {
        ids.push("leave-label".into());
    }
    if ["reply-refused", "head-refused", "derive-stall"].contains(&s.case.as_str())
        || s.case.starts_with("equal-")
    {
        ids.push("witness".into());
    }
    let mut t = Trace {
        runner,
        issued: vec![],
        spent: BTreeSet::new(),
        cancelled: BTreeSet::new(),
        steps: vec![],
        frames: vec![],
        ids,
        input: "First draft".into(),
        selection: json!([0, 0, "none"]),
        focus: None,
        hidden: false,
        marked: None,
        automatic: s.automatic,
    };
    t.frame("Accepted", None);
    if !t.issued.is_empty() {
        t.deliver(0, 200);
    }
    t.land();
    if !s.case.is_empty() {
        cases(&mut t, s);
        return json!({"steps":t.steps,"expected":t.frames,"ids":t.ids,"automatic":s.automatic});
    }
    if s.input == 2 {
        t.edit("", [0, 0]);
    }
    t.act("save");
    let start = 1; // The boot resource is not a mutation send.
    if s.bound != 0 {
        let total = s.bound + usize::from(s.mode == "queue");
        if s.separate {
            for _ in 1..total {
                t.act("save");
            }
        }
        if s.input == 1 {
            t.edit("Later ✎ title", [1, 5]);
        }
        // Drain the accepted work too: a refused last send must never surface
        // later, after the queue has room again.
        for _ in 0..=total {
            if let Some(index) = t.latest("PATCH") {
                t.deliver(index, 200);
                t.land();
            } else {
                break;
            }
        }
    } else {
        if s.count * s.sends == 1 && !s.gap {
            if s.assign {
                t.act("assign0");
            }
            t.act("save");
        }
        if s.input == 1 {
            t.edit("Later ✎ title", [1, 5]);
        }
        for (step, outcome) in s.outcomes.into_iter().enumerate() {
            let offset = if (s.mode == "queue" && s.count == 1) || (s.gap && s.count * s.sends == 1)
            {
                step
            } else if s.reverse {
                1 - step
            } else {
                step
            };
            // Resolve by send ordinal, not by transport ordinal: refreshes can
            // insert GETs between the two PATCH requests.
            let index = t
                .issued
                .iter()
                .enumerate()
                .filter(|(_, w)| w["method"] == "PATCH")
                .nth(offset)
                .map(|(i, _)| i);
            if let Some(index) = index {
                t.deliver(index, outcome);
            } else {
                t.steps
                    .push(json!({"action":"waiting","reason":"request waits behind a refused continuation"}));
                t.frame("Dropped", None);
            }
            if step == 0 && s.gap {
                if s.assign {
                    t.act("assign0");
                }
                t.act("save");
            }
            if step == 0 && s.assign {
                t.act("assign0");
            }
            if !s.deferred {
                t.land();
            }
        }
    }
    t.land();
    t.land();
    if let Some(index) = t.latest("GET") {
        if s.refresh == 2 {
            t.act("save");
            if let Some(send) = t.latest("PATCH") {
                t.deliver(send, 200);
                t.land();
            }
            t.deliver(index, 200);
            if let Some(new) = t.latest("GET") {
                t.deliver(new, 200);
                t.land();
            }
        } else {
            t.deliver(index, if s.refresh == 0 { 200 } else { 0 });
            t.land();
        }
    }
    // Retain an old capability: a duplicate must not run then twice.
    if t.issued.len() > start {
        t.deliver(start, 200);
        t.land();
    }
    if s.hide {
        t.act("leaveSave");
        let pending = t.latest("PATCH");
        assert!(pending.is_some(), "pagehide must have an in-flight send");
        // Page disposal retires the UI owner (LLP 1172.005 E11). The host's
        // lifetime boundary cancels each outstanding request; no further turn
        // enters the disposed runner. A bfcache freeze is outside this product.
        t.hidden = true;
        t.steps.push(json!({"action":"pagehide"}));
        t.frame("Accepted", None);
        if let Some(index) = pending {
            t.deliver(index, 200);
        }
    }
    json!({"steps":t.steps,"expected":t.frames,"ids":t.ids,"automatic":s.automatic})
}

impl Trace {
    fn hide(&mut self) {
        self.hidden = true;
        self.steps.push(json!({"action":"pagehide"}));
        self.frame("Accepted", None);
    }
    fn clock(&mut self, ms: f64) {
        self.runner.set_live_clock(Some(Box::new(move || ms)));
        self.steps.push(json!({"action":"clock","ms":ms}));
        self.frame("Accepted", None);
    }
    fn waiting(&mut self) {
        self.steps.push(json!({"action":"waiting"}));
        self.frame("Dropped", None);
    }
    fn answer(&mut self, method: &str, outcome: u16) {
        if let Some(i) = self.latest(method) {
            self.deliver(i, outcome);
        } else {
            self.waiting();
        }
    }
}
fn cases(t: &mut Trace, s: &Scenario) {
    match s.case.as_str() {
        "unhandled-input" => {
            t.steps
                .push(json!({"action":"unhandled","value":"Typed freely"}));
            t.focus = Some("unhandled".into());
            t.frame("Accepted", None);
        }
        "send-order" | "parameter-order" => {
            t.act("save");
            t.answer("PATCH", 200);
            t.land();
        }
        name if name.starts_with("equal-") => {
            t.act("assign0");
        }
        "derive-stall" => {
            t.act("save");
            t.act("save");
            t.deliver(1, 500);
            t.act("lock");
            t.land();
            t.deliver(2, 500);
            t.land();
        }
        "removed-row" => {
            t.steps.push(json!({"action":"hold","id":"button-a"}));
            t.frame("Accepted", None);
            t.act("save");
            t.answer("PATCH", 200);
            t.land();
            t.answer("GET", 295);
            t.steps.push(json!({"action":"held"}));
            assert_eq!(retired_callback(s), exact_engine_api::Verdict::Dropped);
            t.frame("Dropped", None);
        }
        name if name.starts_with("composition") => {
            // A composition postpones writes, not hearing: the `input` reader is
            // told each change of the text and nothing twice (LLP 1172.011.000 §4).
            fn hear(t: &mut Trace, text: &str) {
                t.runner.act("edit", vec![Value::str(text)]).unwrap();
                let key = t.runner.kernel().find_first_by_test_id("title").unwrap();
                let bound = t.runner.kernel().node_by_key(key).unwrap();
                t.input = bound.props.str(PropId::Value).unwrap().into();
            }
            t.act("save");
            for repeat in 0..2 {
                let before = t.input.clone();
                for (event, value) in [
                    ("compositionstart", ""),
                    ("marked", "に"),
                    ("marked", "日本"),
                ] {
                    if event == "marked" {
                        hear(t, value);
                        t.marked = Some(value.into());
                        t.selection = json!([
                            value.encode_utf16().count(),
                            value.encode_utf16().count(),
                            "none"
                        ]);
                    }
                    t.focus = Some("title".into());
                    t.steps
                        .push(json!({"action":"composition","event":event,"value":value}));
                    t.frame("Accepted", None);
                }
                if repeat == 0 {
                    t.answer("PATCH", 200);
                    t.land();
                }
                // A cancellation leaves the text the composition began with, and that is an edit.
                let cancelled = name == "composition-cancel";
                let text = if cancelled {
                    before
                } else {
                    "日本語".into()
                };
                hear(t, &text);
                t.marked = None;
                t.selection = json!([
                    t.input.encode_utf16().count(),
                    t.input.encode_utf16().count(),
                    "none"
                ]);
                t.steps
                    .push(json!({"action":"composition","event":"compositionend","value":text,"cancelled":cancelled}));
                t.frame("Accepted", None);
                t.steps
                    .push(json!({"action":"composition","event":"trailing","value":text}));
                t.frame("Accepted", None);
            }
            t.edit("After composition", [1, 4]);
        }
        "action-status" => {
            t.act("save");
            t.answer("PATCH", 500);
            t.land();
            t.act("save");
            t.answer("PATCH", 200);
            t.land();
        }
        "parallel" => {
            t.act("save");
            t.act("save");
            t.deliver(2, 500);
            t.deliver(1, 200);
        }
        "parallel-bound" => {
            t.act("save");
        }
        "reply-refused" => {
            t.act("save");
            t.deliver(1, 200);
            t.deliver(1, 200);
            t.land();
        }
        "assignment-refused" => {
            t.act("save");
            t.act("refuseAssign");
            t.deliver(1, 200);
            t.land();
            t.act("assign0");
        }
        "head-refused" => {
            t.act("save");
            t.act("save");
            t.deliver(1, 500);
            t.act("lock");
            t.land();
            t.answer("PATCH", 200);
            t.land();
            t.land();
            t.answer("PATCH", 200);
            t.land();
            t.act("unlock");
            t.land();
            t.answer("PATCH", 200);
            t.land();
        }
        "gate-slot" | "gate-not-pending" | "gate-pending" => {
            t.act("save");
            t.answer("PATCH", 200);
            t.land();
            let refresh = t.latest("GET");
            if s.case == "gate-slot" {
                t.act("toggle");
            } else {
                t.act("save");
            }
            if let Some(i) = refresh {
                t.deliver(i, 200);
            }
            if s.case == "gate-slot" {
                t.act("toggle");
            } else {
                t.answer("PATCH", 200);
                t.land();
            }
            t.answer("GET", 200);
            t.land();
        }
        "then-state" => {
            t.act("save");
            t.deliver(1, 200);
            t.act("assign0");
            t.edit("Current edit", [1, 5]);
            t.land();
        }
        "queue-batch" => {
            t.act("save");
            for _ in 0..63 {
                t.act("save");
            }
            t.act("pair");
            for _ in 0..64 {
                t.answer("PATCH", 200);
                t.land();
            }
            t.act("save");
            t.answer("PATCH", 200);
            t.land();
        }
        "refresh-recovery" => {
            for outcome in [0, 200] {
                t.act("save");
                t.answer("PATCH", 200);
                t.land();
                t.answer("GET", outcome);
                t.land();
            }
        }
        "arguments" => {
            t.act("save");
            t.act("changeId");
            t.edit("Queued title", [0, 3]);
            t.act("save");
            t.act("pair");
            t.act("resetId");
            t.act("save");
            t.edit("After sends", [1, 4]);
            for _ in 0..5 {
                t.answer("PATCH", 200);
                t.land();
            }
        }
        "clock" => {
            t.act("save");
            t.deliver(2, 200);
            t.clock(9.);
            t.deliver(1, 200);
            t.land();
            t.land();
        }
        "hide-waiting" => {
            t.act("save");
            t.act("save");
            t.hide();
            t.deliver(1, 200);
            t.land();
            t.waiting();
        }
        "hide-armed" => {
            t.act("save");
            t.deliver(1, 200);
            t.hide();
            t.land();
        }
        "repeat-key" => {
            for _ in 0..2 {
                t.act("save");
                t.answer("PATCH", 200);
                t.land();
                if let Some(i) = t.latest("GET") {
                    t.deliver(i, 297);
                }
                t.land();
            }
        }
        name => {
            let outcome = match name {
                "json-array" => 290,
                "json-object" => 291,
                "json-word" => 292,
                "json-trailing" => 293,
                "json-top" => 294,
                "201" => 201,
                "204" => 204,
                "shape" => 298,
                "json" => 299,
                "timeout" => 1,
                "refused" => 2,
                _ => panic!("unknown case {name}"),
            };
            t.act("save");
            t.answer("PATCH", outcome);
            t.land();
        }
    }
}

fn retired_callback(s: &Scenario) -> exact_engine_api::Verdict {
    use exact_core_engine::{CoreEngine, HostInputs};
    use exact_engine_api::*;
    struct Mono;
    impl StyledPlatform for Mono {
        fn measure(&self, r: &Measurement<'_>) -> Metrics {
            let len: usize = r.runs.iter().map(|run| run.text.len()).sum();
            let size = r.runs[0].style.font_size;
            Metrics {
                width: len as f32 * size / 2.,
                height: size,
                baseline: size * 0.8,
            }
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("app.contract");
    std::fs::write(&path, saves_product::source(s)).unwrap();
    let plan = contract::compile_path(&path).unwrap();
    let mut e = CoreEngine::new(
        plan,
        1,
        HostInputs {
            viewport: Viewport {
                width: 390.,
                height: 844.,
                font: 17.,
            },
            platform: Box::new(Mono),
            column: exact_kernel::style::metrics::column(),
        },
    )
    .unwrap();
    e.open("/").unwrap();
    let first = e.take_work().remove(0);
    let response = |body| Reply::Response {
        status: 200,
        headers: vec![],
        body: serde_json::to_vec(&body).unwrap(),
    };
    assert_eq!(
        e.deliver(
            &first.capability,
            response(json!([{"id":"a","title":"Saved 1"}]))
        ),
        Verdict::Accepted
    );
    let Answered::Node(Some(row)) = e
        .sync(Question::Find {
            test_id: "button-a".into(),
        })
        .unwrap()
    else {
        panic!("missing callback row")
    };
    let shown = e.take_revision().unwrap().unwrap();
    let generation = shown
        .nodes
        .iter()
        .find(|n| n.node == row)
        .unwrap()
        .generation;
    let Answered::Node(Some(save)) = e
        .sync(Question::Find {
            test_id: "save".into(),
        })
        .unwrap()
    else {
        panic!("missing save")
    };
    e.post(Event::Press { node: save });
    assert_eq!(e.run(), Verdict::Accepted);
    let patch = e
        .take_work()
        .into_iter()
        .find(|w| w.method == "PATCH")
        .unwrap();
    assert_eq!(
        e.deliver(
            &patch.capability,
            response(json!({"id":"a","title":"Saved 2"}))
        ),
        Verdict::Accepted
    );
    let refresh = e
        .take_work()
        .into_iter()
        .find(|w| w.method == "GET")
        .unwrap();
    assert_eq!(
        e.deliver(&refresh.capability, response(json!([]))),
        Verdict::Accepted
    );
    e.post(Event::Shown {
        revision: shown.header.revision,
        generation,
        input: Box::new(Event::Press { node: row }),
    });
    let verdict = e.run();
    assert!(e.turns(0).last().unwrap().writes.is_empty());
    assert!(e.take_work().is_empty());
    verdict
}
