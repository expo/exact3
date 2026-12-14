use exact_core_engine::{Capability, CoreEngine, HostInputs};
use exact_engine_api::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const TEXTS: &[&str] = &[
    "count",
    "pending",
    "failed",
    "error",
    "list",
    "extra-count",
    "extra-pending",
    "extra-failed",
    "extra-error",
];
pub fn app() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web-fixture/feed")
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum Step {
    Refresh,
    RefreshExtra,
    Toggle,
    Foreign,
    OtherConstruction,
    Reply { ticket: usize, outcome: u8 },
    Latest { resource: usize, outcome: u8 },
    Drop { ticket: usize },
}
// The bounded alphabet retains every old ticket, so a second reply is a duplicate
// or a late arrival. Drop leaves authority pending and sends no completion.
pub fn schedules(bound: usize) -> Vec<Vec<Step>> {
    fn extend(
        out: &mut Vec<Vec<Step>>,
        prefix: &mut Vec<Step>,
        bound: usize,
        issued: usize,
        gate: bool,
    ) {
        out.push(prefix.clone());
        if prefix.len() == bound {
            return;
        }
        let mut alphabet = vec![Step::Refresh, Step::Toggle];
        for ticket in 0..issued {
            alphabet.push(Step::Drop { ticket });
            for outcome in 0..8 {
                alphabet.push(Step::Reply { ticket, outcome });
            }
        }
        for step in alphabet {
            let (next, on) = match step {
                Step::Refresh => (issued + 1, gate),
                Step::Toggle => (issued + usize::from(!gate), !gate),
                _ => (issued, gate),
            };
            prefix.push(step);
            extend(out, prefix, bound, next, on);
            prefix.pop();
        }
    }
    let mut result = vec![];
    extend(&mut result, &mut vec![], bound, 1, false);
    result
}
pub fn reply(ticket: usize, outcome: u8) -> Reply {
    reply_keys(ticket, outcome, 0)
}
pub fn reply_keys(ticket: usize, outcome: u8, keys: usize) -> Reply {
    match outcome {
        0 => Reply::Response {
            status: 200,
            headers: vec![],
            body: {
                let patterns = [
                    ["a", "b", "c"],
                    ["a", "a", "b"],
                    ["a", "b", "a"],
                    ["a", "a", "a"],
                ];
                let mut rows: Vec<_> = patterns[keys]
                    .iter()
                    .enumerate()
                    .map(|(i, id)| json!({"id":id,"title":format!("Answer {ticket}.{i}")}))
                    .collect();
                if ticket % 2 == 1 {
                    rows.reverse();
                }
                serde_json::to_vec(&rows).unwrap()
            },
        },
        8 => Reply::Response {
            status: 200,
            headers: vec![],
            body: b"[]".to_vec(),
        },
        1 => Reply::Response {
            status: 503,
            headers: vec![],
            body: b"unavailable".to_vec(),
        },
        2 => Reply::Response {
            status: 200,
            headers: vec![],
            body: b"invalid json".to_vec(),
        },
        n => Reply::Failed {
            kind: [
                FailureKind::Network,
                FailureKind::Timeout,
                FailureKind::Refused,
                FailureKind::Status,
                FailureKind::Decode,
            ][(n - 3) as usize],
            message: "scheduled failure".into(),
        },
    }
}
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
fn engine(plan: &[u8], session: u64) -> CoreEngine {
    let plan = exact_plan::Plan::decode(plan).unwrap();
    CoreEngine::new(
        plan,
        session,
        HostInputs {
            viewport: Viewport {
                width: 390.,
                height: 844.,
                font: 17.,
            },
            platform: Box::new(Mono),
            column: exact_kernel_style::style::metrics::column(),
        },
    )
    .unwrap()
}
pub fn trace(plan: &[u8], steps: &[Step]) -> Vec<Value> {
    trace_keys(plan, steps, 0)
}
pub fn trace_keys(plan: &[u8], steps: &[Step], keys: usize) -> Vec<Value> {
    let mut engine = engine(plan, 1);
    engine.open("/").unwrap();
    let mut tickets: Vec<Capability> = vec![];
    let mut frames = vec![frame(&mut engine, &mut tickets, "Accepted", None)];
    for step in steps {
        let resolved;
        let step = if let Step::Latest { resource, outcome } = step {
            let suffix = if *resource == 0 { "/feed" } else { "/extra" };
            let latest = frames
                .iter()
                .flat_map(|f| f["released"].as_array().unwrap())
                .rfind(|w| w["url"].as_str().unwrap().ends_with(suffix));
            resolved = latest
                .map(|w| Step::Reply {
                    ticket: w["ticket"].as_u64().unwrap() as usize - 1,
                    outcome: *outcome,
                })
                .unwrap_or(Step::Drop { ticket: 0 });
            &resolved
        } else {
            step
        };
        let verdict = match step {
            Step::Refresh | Step::RefreshExtra | Step::Toggle => {
                let Answered::Node(Some(node)) = engine
                    .sync(Question::Find {
                        test_id: if matches!(step, Step::Refresh) {
                            "refresh"
                        } else if matches!(step, Step::RefreshExtra) {
                            "refresh-extra"
                        } else {
                            "toggle"
                        }
                        .into(),
                    })
                    .unwrap()
                else {
                    panic!("button missing")
                };
                assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
                engine.run()
            }
            Step::Reply { ticket, outcome } => {
                engine.deliver(&tickets[*ticket], reply_keys(*ticket, *outcome, keys))
            }
            Step::Foreign | Step::OtherConstruction => {
                let mut peer =
                    self::engine(plan, if matches!(step, Step::Foreign) { 2 } else { 1 });
                peer.open("/").unwrap();
                let work = peer.take_work();
                let capability = &work[0].capability;
                assert_eq!(capability.info().ticket, tickets[0].info().ticket);
                engine.deliver(capability, reply(0, 0))
            }
            Step::Drop { .. } => Verdict::Dropped,
            Step::Latest { .. } => unreachable!(),
        };
        let delivery = if let Step::Reply { ticket, .. } = step {
            Some(json!({"ticket":tickets[*ticket].info().ticket,"verdict":verdict}))
        } else if matches!(step, Step::Foreign | Step::OtherConstruction) {
            Some(json!({"ticket":tickets[0].info().ticket,"verdict":verdict}))
        } else {
            None
        };
        frames.push(frame(
            &mut engine,
            &mut tickets,
            &format!("{verdict:?}"),
            delivery,
        ));
    }
    frames
}
fn frame(
    engine: &mut CoreEngine,
    tickets: &mut Vec<Capability>,
    verdict: &str,
    delivery: Option<Value>,
) -> Value {
    let work = engine.take_work();
    let released: Vec<_> = work.iter().map(|w| json!({"ticket":w.capability.info().ticket,"method":w.method,"url":w.url,"body":String::from_utf8(w.body.clone()).unwrap(),"forced":w.forced})).collect();
    tickets.extend(work.into_iter().map(|w| w.capability));
    let cancelled = engine.take_cancelled();
    let mut deliveries: Vec<_> = delivery.into_iter().collect();
    for ticket in &cancelled {
        let capability = tickets.iter().find(|c| c.info().ticket == *ticket).unwrap();
        let verdict = engine.deliver(
            capability,
            Reply::Failed {
                kind: FailureKind::Refused,
                message: "aborted".into(),
            },
        );
        deliveries.push(json!({"ticket":ticket,"verdict":verdict}));
    }
    let mut texts = BTreeMap::new();
    for id in TEXTS {
        let Answered::Node(Some(node)) = engine
            .sync(Question::Find {
                test_id: (*id).into(),
            })
            .unwrap()
        else {
            panic!("missing {id}")
        };
        let Answered::Texts(text) = engine.sync(Question::Text { node }).unwrap() else {
            panic!()
        };
        texts.insert(*id, text.join(""));
    }
    json!({"verdict":verdict,"released":released,"cancelled":cancelled,"texts":texts,"deliveries":deliveries})
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scenario {
    pub name: String,
    pub keys: usize,
    pub gate: usize,
    pub nesting: usize,
    pub style: usize,
    pub gated: usize,
    pub steps: Vec<Step>,
}
pub fn product() -> Vec<Scenario> {
    let mut out = vec![];
    for gated in 0..2 {
        for keys in 0..4 {
            for gate in 0..5 {
                for nesting in 0..3 {
                    for style in 0..3 {
                        // Closed words: each outcome followed by refresh/removal; each target at both slot states.
                        let words = (0..2)
                            .flat_map(|open| {
                                (0..2).map(move |outcome| {
                                    let mut word = vec![
                                        Step::Latest {
                                            resource: 1 - gated,
                                            outcome,
                                        },
                                        Step::Refresh,
                                        Step::Latest {
                                            resource: 0,
                                            outcome: 8,
                                        },
                                    ];
                                    if open == 1 {
                                        word.insert(0, Step::Toggle);
                                    }
                                    word
                                })
                            })
                            .chain((0..2).flat_map(|target| {
                                (0..2).map(move |open| {
                                    let refresh = if target == 0 {
                                        Step::Refresh
                                    } else {
                                        Step::RefreshExtra
                                    };
                                    let mut word = vec![];
                                    if open == 1 {
                                        word.push(Step::Toggle);
                                    }
                                    word.push(refresh);
                                    word
                                })
                            }));
                        let words = words.chain(std::iter::once(vec![
                            Step::Latest {
                                resource: 1 - gated,
                                outcome: 0,
                            },
                            Step::Refresh,
                            Step::Latest {
                                resource: 0,
                                outcome: 8,
                            },
                        ]));
                        for (word, steps) in words.enumerate() {
                            out.push(Scenario{name:format!("keys{keys}-gate{gate}-nest{nesting}-style{style}-gated{gated}-word{word}"),keys,gate,nesting,style,gated,steps});
                        }
                    }
                }
            }
        }
    }
    out
}
pub fn replace_once(source: &mut String, from: &str, to: &str) {
    let mut matches = source.match_indices(from);
    let (at, _) = matches
        .next()
        .unwrap_or_else(|| panic!("missing fixture text: {from}"));
    assert!(matches.next().is_none(), "ambiguous fixture text: {from}");
    source.replace_range(at..at + from.len(), to);
}

pub fn source(s: &Scenario) -> String {
    let mut source = include_str!("../../../apps/web-fixture/feed/app.contract").to_owned();
    if s.style == 1 {
        replace_once(&mut source, "    column:\n", "    column font-size=24:\n");
    }
    let gates = [
        "enabled",
        "!pending(feed)",
        "failed(feed)",
        "enabled && !pending(feed)",
        "enabled && failed(feed)",
    ];
    if s.gated == 0 {
        replace_once(
            &mut source,
            "entries(\"feed\") as",
            "entries(\"feed\") when enabled as",
        );
        replace_once(
            &mut source,
            "entries(\"extra\") when enabled as",
            "entries(\"extra\") as",
        );
    }
    let gate = gates[s.gate].replace("feed", if s.gated == 0 { "extra" } else { "feed" });
    replace_once(&mut source, "when enabled", &format!("when {gate}"));
    replace_once(
        &mut source,
        "  action toggle:",
        "  action refreshExtra:\n    refresh extra\n  action toggle:",
    );
    replace_once(&mut source, "      button press=toggle", "      button press=refreshExtra testId=\"refresh-extra\":\n        text \"Refresh extra\"\n      button press=toggle");
    let count = "text `${feed.length}` testId=\"count\"";
    let style = ["width=100", "font-size=\"1rem\"", "display=\"block\""][s.style];
    replace_once(&mut source, count, &format!("{count} {style}"));
    let row = "          text entry.title testId=`row-${entry.id}`";
    let each = "        for entry in feed key=entry.id:";
    match s.nesting {
        1 => {
            let inside_row = format!(
                "          match failure(feed):\n            some(f):\n              text f.code\n            none:\n    {row}"
            );
            replace_once(&mut source, row, &inside_row);
        }
        2 => {
            let around_list = format!(
                "        match failure(feed):\n          some(f):\n            text \"\"\n          none:\n    {each}\n    {row}"
            );
            replace_once(&mut source, &format!("{each}\n{row}"), &around_list);
        }
        _ => {}
    }
    source
}
