mod support;
use exact_core_engine::{Capability, CoreEngine, HostInputs};
use exact_engine_api::{
    Calls, Engine, Event, Measurement, Metrics, Reply, StyledPlatform, Verdict, Viewport,
};
use exact_engine_carrier::{serve_on, Adapter, Answered, Asked, MARK};
use exact_engine_wire as wire;
use exact_runner::{DataError, DataSource, Value};
use serde_json::Value as Json;
use std::collections::{BTreeMap, BTreeSet};
struct Fixed;
impl StyledPlatform for Fixed {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let size = r.runs[0].style.font_size;
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}
struct Probe;
impl DataSource for Probe {
    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        match source {
            "query" => Ok(Value::record(vec![args[0].clone()])),
            "trap" => panic!("the call trapped"),
            "unavailable" => Err(DataError::Unavailable("not available".into())),
            _ => Err(DataError::UnknownSource(source.into())),
        }
    }
}
fn engine(session: u64) -> CoreEngine {
    let plan = contract::compile("shape Answer\n  value: string\ncomponent App\n  state argument = \"first\"\n  action change(value: string)\n    argument = value\n  resource result = query(argument) as shape Answer\n  view\n    column\n      input value=argument input=change testId=\"argument\" aria-label=\"Argument\"\n      text result.value\n").unwrap();
    CoreEngine::new(
        plan,
        session,
        HostInputs {
            viewport: Viewport {
                width: 390.,
                height: 844.,
                font: 17.,
            },
            platform: Box::new(Fixed),
            column: exact_kernel::style::metrics::column(),
        },
    )
    .unwrap()
}
fn answer(call: &exact_engine_api::Call<Capability>) -> Reply {
    let asked = Asked {
        key: 11,
        source: call.source.clone(),
        args: call.args.clone(),
    };
    let line = serde_json::to_string(&asked).unwrap() + "\n";
    let mut output = vec![];
    serve_on(Probe, std::io::Cursor::new(line), &mut output);
    let text = String::from_utf8(output).unwrap();
    let line = text.lines().find_map(|l| l.strip_prefix(MARK)).unwrap();
    let answered: Answered = serde_json::from_str(line).unwrap();
    assert_eq!(answered.key, asked.key);
    answered.reply
}
#[test]
fn carrier_process() {
    if std::env::var_os("EXACT_WIRE_NATIVE_PROBE").is_some() {
        exact_engine_carrier::serve(Probe);
        std::process::exit(0);
    }
}
#[test]
fn native_carrier_runs_one_call_over_real_process_pipes() {
    let mut engine = engine(7);
    engine.open("/").unwrap();
    let call = engine.take_calls().remove(0);
    let (send, receive) = std::sync::mpsc::channel();
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "carrier_process", "--nocapture"])
        .env("EXACT_WIRE_NATIVE_PROBE", "1");
    let mut carrier = exact_engine_carrier::Carrier::start(command, move |heard| {
        let _ = send.send(heard);
    })
    .unwrap();
    carrier
        .ask(&Asked {
            key: 11,
            source: call.source.clone(),
            args: call.args.clone(),
        })
        .unwrap();
    let heard = receive
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let exact_engine_carrier::Heard::Answered(answered) = heard else {
        panic!("expected one answer, got {heard:?}");
    };
    assert_eq!(answered.key, 11);
    assert_eq!(
        engine.deliver(&call.capability, answered.reply),
        Verdict::Accepted
    );
    assert!(receive.try_recv().is_err());
    drop(carrier);
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Observation {
    verdict: String,
    spend: bool,
    failure: Option<String>,
}
fn native(case: &Json) -> Result<Observation, String> {
    let mut engine = engine(7);
    engine.open("/").unwrap();
    let call = engine.take_calls().remove(0);
    let info = call.capability.info();
    if case.get("generation").and_then(Json::as_u64) == Some(0) {
        return Err(
            "native authority exposes no independently supplied zero carrier generation".into(),
        );
    }
    let supported = [
        "name",
        "verdict",
        "spend",
        "rule",
        "pair",
        "corrupts",
        "typed",
        "malformed",
        "phase",
        "session",
        "unknown",
        "failure",
        "generation",
    ];
    let unsupported: Vec<_> = case
        .as_object()
        .unwrap()
        .keys()
        .filter(|k| !supported.contains(&k.as_str()))
        .cloned()
        .collect();
    if !unsupported.is_empty() {
        // The app-call capability carries a live engine lease. The carrier has no input
        // for independently supplying an owner or generation within that lease.
        assert!(
            ((1 << 52)..(1 << 53)).contains(&info.generation),
            "a native release has a construction generation within the exact JSON integer range"
        );
        assert_ne!(info.owner, 0, "a live app call has an issued owner lease");
        return Err(format!(
            "native interface has no independent {} input",
            unsupported.join(", ")
        ));
    }
    let faults: Vec<_> = case
        .get("corrupts")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter_map(Json::as_str)
        .collect();
    if faults
        .iter()
        .any(|f| !["truncated", "trailing"].contains(f))
    {
        return Err(format!(
            "native line protocol has no {} frame input",
            faults.join(", ")
        ));
    }
    if !faults.is_empty() {
        let asked = Asked {
            key: 11,
            source: "query".into(),
            args: Value::list(vec![Value::str("value")]).to_bytes(),
        };
        let mut line = serde_json::to_string(&asked).unwrap();
        if faults.contains(&"truncated") {
            line.pop();
        }
        if faults.contains(&"trailing") {
            line.push('x');
        }
        let mut output = Vec::new();
        serve_on(Probe, std::io::Cursor::new(line + "\n"), &mut output);
        // Start returning a verdict here as soon as the real native path does so.
        if output.is_empty() {
            return Ok(Observation {
                verdict: "NoReply".into(),
                spend: false,
                failure: None,
            });
        }
        let text = String::from_utf8(output).unwrap();
        let line = text
            .lines()
            .find_map(|l| l.strip_prefix(MARK))
            .expect("native response must name its verdict");
        let heard: Answered = serde_json::from_str(line).unwrap();
        let verdict = engine.deliver(&call.capability, heard.reply);
        return Ok(Observation {
            verdict: format!("{verdict:?}"),
            spend: true,
            failure: None,
        });
    }
    if case.get("generation").is_some() {
        engine = self::engine(7);
        engine.open("/").unwrap();
        engine.take_calls();
    }
    if case.get("session").and_then(Json::as_u64) == Some(8) {
        engine = self::engine(8);
        engine.open("/").unwrap();
        engine.take_calls();
    }
    if case.get("unknown").and_then(Json::as_bool) == Some(true) {
        engine = self::engine(case.get("session").and_then(Json::as_u64).unwrap_or(7));
    }
    let phase = case.get("phase").and_then(Json::as_str).unwrap_or("Live");
    if phase == "Spent" && case.get("unknown").and_then(Json::as_bool) != Some(true) {
        engine.deliver(&call.capability, answer(&call));
    }
    if phase == "Cancelled" && case.get("unknown").and_then(Json::as_bool) != Some(true) {
        let node = match engine
            .sync(exact_engine_api::Question::Find {
                test_id: "argument".into(),
            })
            .unwrap()
        {
            exact_engine_api::Answered::Node(Some(n)) => n,
            _ => panic!("input missing"),
        };
        engine.post(Event::Text {
            node,
            text: "second".into(),
        });
        assert_eq!(engine.run(), Verdict::Accepted);
        assert!(engine.take_cancelled().contains(&info.ticket));
    }
    let failure = case.get("failure").and_then(Json::as_str);
    let (reply, failure_kind) = if let Some(failure) = failure {
        let source = if failure == "Trap" {
            "trap"
        } else {
            "unavailable"
        };
        let reply = Adapter(Probe).answer(source, &Value::list(vec![]).to_bytes());
        let kind = match &reply {
            Reply::Called(Err(f)) => Some(format!("{:?}", f.kind)),
            _ => panic!("failure probe succeeded"),
        };
        (reply, kind)
    } else if case.get("malformed").and_then(Json::as_bool) == Some(true) {
        (Reply::Called(Ok(vec![255])), None)
    } else if case.get("typed").and_then(Json::as_bool) == Some(false) {
        (Reply::Called(Ok(Value::Number(3.).to_bytes())), None)
    } else {
        (answer(&call), None)
    };
    let verdict = engine.deliver(&call.capability, reply);
    let after = engine.deliver(&call.capability, answer(&call));
    let spend = phase == "Live" && after == Verdict::Consumed;
    Ok(Observation {
        verdict: format!("{verdict:?}"),
        spend,
        failure: failure_kind,
    })
}
fn wire(case: &Json) -> Observation {
    let (frame, context, entries) = support::fixtures::fixture(case);
    let mut bytes = wire::write(&frame, &mut wire::Work::default()).unwrap();
    support::fixtures::corrupt(&mut bytes, case);
    let (decoded, decision) = wire::receive(
        &mut wire::Table { entries: &entries },
        context,
        &bytes,
        |_, frame| match &frame.message {
            wire::Message::Reply { payload, .. } => Value::from_bytes(payload)
                .ok()
                .is_some_and(|v| v.as_str().is_some()),
            _ => panic!("checked non-value"),
        },
        &mut wire::Work::default(),
    );
    Observation {
        verdict: format!("{:?}", decision.verdict),
        spend: decision.spend,
        failure: decoded.as_ref().and_then(|frame| match frame.message {
            wire::Message::Reply { failure, .. } | wire::Message::Control { failure, .. }
                if failure != wire::Failure::None =>
            {
                Some(format!("{failure:?}"))
            }
            _ => None,
        }),
    }
}
fn cases() -> Vec<Json> {
    serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/cases.json"))).unwrap()
}
fn observed() -> BTreeMap<String, (Observation, Result<Observation, String>)> {
    cases()
        .iter()
        .map(|case| {
            (
                case["name"].as_str().unwrap().into(),
                (wire(case), native(case)),
            )
        })
        .collect()
}
fn validate(
    table: &toml::Value,
    observed: &BTreeMap<String, (Observation, Result<Observation, String>)>,
) -> Vec<String> {
    let mut errors = Vec::new();
    let mut seen = BTreeSet::new();
    for kind in ["trace", "missing"] {
        for row in table[kind].as_array().unwrap() {
            let name = row["case"].as_str().unwrap();
            if !seen.insert(name) {
                errors.push(format!("{name}: duplicate evidence"));
            }
            let Some((wire, native)) = observed.get(name) else {
                errors.push(format!("{name}: no generated case"));
                continue;
            };
            if row.get("wire").and_then(toml::Value::as_str) != Some(&wire.verdict)
                || row.get("wire_spend").and_then(toml::Value::as_bool) != Some(wire.spend)
            {
                errors.push(format!(
                    "{name}: stored wire verdict or spending differs from executed case {wire:?}"
                ));
            }
            if row["rule"].as_str().is_none_or(str::is_empty) {
                errors.push(format!("{name}: rule missing"));
            }
            match (kind, native) {
                ("missing", Ok(native)) => errors.push(format!(
                    "{name}: native now returns {native:?}; replace the missing row"
                )),
                ("missing", Err(_)) => {
                    if row["gap"].as_str().is_none_or(str::is_empty) {
                        errors.push(format!("{name}: missing gap reason"));
                    }
                }
                ("trace", Err(reason)) => {
                    errors.push(format!("{name}: native trace unavailable: {reason}"))
                }
                ("trace", Ok(native)) => {
                    if row["native"].as_str() != Some(&native.verdict)
                        || row.get("native_spend").and_then(toml::Value::as_bool)
                            != Some(native.spend)
                        || row.get("native_failure").and_then(toml::Value::as_str)
                            != native.failure.as_deref()
                    {
                        errors.push(format!(
                            "{name}: stored native trace differs from executed {native:?}"
                        ));
                    }
                }
                _ => unreachable!(),
            }
        }
    }
    for name in observed.keys().filter(|n| !n.contains(" + ")) {
        if !seen.contains(name.as_str()) {
            errors.push(format!("{name}: unrecorded native evidence"));
        }
    }
    errors
}
fn gap_list(
    observed: &BTreeMap<String, (Observation, Result<Observation, String>)>,
) -> Vec<String> {
    observed
        .iter()
        .filter_map(|(name, (wire, native))| match native {
            Ok(native) if native == wire => None,
            Ok(native) => Some(format!("{name}: native={native:?}; wire={wire:?}")),
            Err(reason) => Some(format!("{name}: {reason}; wire={wire:?}")),
        })
        .collect()
}
#[test]
fn native_traces_are_evidence_and_never_the_verdict_oracle() {
    let observed = observed();
    let table: toml::Value = include_str!("native-expectations.toml").parse().unwrap();
    let errors = validate(&table, &observed);
    if !errors.is_empty() {
        eprintln!("EVIDENCE_BEGIN");
        for (name, (wire, native)) in observed.iter().filter(|(n, _)| !n.contains(" + ")) {
            match native {
                Ok(native)=>{eprintln!("[[trace]]\ncase = {name:?}\nwire = {:?}\nwire_spend = {}\nnative = {:?}\nnative_spend = {}\nrule = \"1177.023/step1-order\"",wire.verdict,wire.spend,native.verdict,native.spend);if let Some(failure)=&native.failure {eprintln!("native_failure = {failure:?}");}},
                Err(gap)=>eprintln!("[[missing]]\ncase = {name:?}\nwire = {:?}\nwire_spend = {}\nrule = \"1177.023/step1-order\"\ngap = {gap:?}",wire.verdict,wire.spend),
            }
        }
        eprintln!("EVIDENCE_END");
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    for line in gap_list(&observed) {
        eprintln!("NATIVE GAP {line}");
    }
    eprintln!("native schedules compared={}", observed.len());
}
#[test]
fn seeded_native_wire_columns_and_missing_rows_are_checked() {
    let observed = observed();
    let good: toml::Value = include_str!("native-expectations.toml").parse().unwrap();
    assert!(validate(&good, &observed).is_empty());
    for kind in ["trace", "missing"] {
        for i in 0..good[kind].as_array().unwrap().len() {
            let mut bad = good.clone();
            bad[kind][i]["wire"] = "Trap".into();
            assert!(!validate(&bad, &observed).is_empty());
            let mut bad = good.clone();
            bad[kind][i]["wire_spend"] = (!good[kind][i]["wire_spend"].as_bool().unwrap()).into();
            assert!(!validate(&bad, &observed).is_empty());
        }
    }
    for row in good["missing"].as_array().unwrap() {
        let mut changed = observed.clone();
        let name = row["case"].as_str().unwrap();
        let wire = changed[name].0.clone();
        changed.get_mut(name).unwrap().1 = Ok(wire);
        assert!(
            !validate(&good, &changed).is_empty(),
            "native verdict escaped a missing row"
        );
    }
}
