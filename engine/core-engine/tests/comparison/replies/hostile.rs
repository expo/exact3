//! Plans a compiler would not write, sends that cannot be assembled, non-finite
//! arguments and reads from every scope, each through both engines: equal, or the
//! core refuses the plan by key at admission.
use super::*;
use exact_plan::{FieldsRange, FieldsRow, TypeKind, TypesId, TypesRow};

fn compile(name: &str, source: &str, kind: plans::Kind) -> plans::Fixture {
    let plan = contract::compile(source).unwrap_or_else(|e| panic!("{name}: {e:?}\n{source}"));
    plans::Fixture {
        name: name.into(),
        plan: Plan::decode(&plan.encode()).unwrap(),
        kind,
    }
}

fn rebuilt(name: &str, plan: Plan, kind: plans::Kind) -> plans::Fixture {
    plans::Fixture {
        name: name.into(),
        plan: Plan::decode(&plan.encode()).expect("a structurally valid plan"),
        kind,
    }
}

const SHAPES: &str = r#"shape Item
  name: string
  note: option<string>

shape Answer
  item: Item
  count: number

source readFirst(q: string) as shape Answer
  url "https://data.example.test/items/{q}"

source readSecond() as shape Answer
  url "https://data.example.test/items"
"#;

fn scopes() -> plans::Fixture {
    let source = format!(
        r#"{SHAPES}
source save(q: string) as shape Answer
  url "https://data.example.test/saved/{{q}}"
  method "POST"
  body json

component App
  state q = "start"
  state open = true
  state rows = [1, 2]
  resource first = readFirst(q) as shape Answer
  resource second = readSecond() as shape Answer
  mutation saved as shape Answer refreshes first
  derive phase = `${{pending(first)}} ${{failed(first)}} ${{first.count}} ${{pending(saved)}} ${{failed(saved)}}`
  action sendOne
    send saved = save(q)
  action refreshFirst
    refresh first
  action toggle
    open = !open
  view
    column
      text phase testId="derived"
      if open
        text `${{pending(first)}} ${{failed(first)}} ${{first.count}} ${{pending(saved)}} ${{failed(saved)}}` testId="arm"
      for r in rows key=r
        text `${{r}} ${{pending(first)}} ${{failed(first)}} ${{first.item.name}} ${{pending(saved)}} ${{failed(saved)}}` testId=`row-${{r}}`
      button "Send" press=sendOne testId="send" width=96
      button "Refresh" press=refreshFirst testId="refresh" width=96
      button "Toggle" press=toggle testId="toggle" width=96
"#
    );
    compile("scopes", &source, plans::Kind::Mutation)
}

fn scope_schedules() -> Vec<(&'static str, Vec<Input>)> {
    use Answer::*;
    use Input::*;
    vec![
        ("before", vec![Observe]),
        ("settled", vec![Drain(false, Value(1))]),
        ("failed", vec![Reply(0, Failure(FailureKind::Network))]),
        (
            "during-send",
            vec![Drain(false, Value(1)), Press("send"), Observe],
        ),
        (
            "after-send",
            vec![
                Drain(false, Value(1)),
                Press("send"),
                Drain(false, Value(2)),
            ],
        ),
        (
            "send-failed",
            vec![
                Drain(false, Value(1)),
                Press("send"),
                Reply(2, Failure(FailureKind::Timeout)),
                Drain(false, Value(3)),
            ],
        ),
        (
            "arm-remounted",
            vec![
                Press("toggle"),
                Drain(false, Value(1)),
                Press("toggle"),
                Press("refresh"),
            ],
        ),
    ]
}

/// A send whose header value has a line break, in each mode, with its refresh target.
fn assembly(mode: &str) -> plans::Fixture {
    let source = format!(
        r#"{SHAPES}
source save(q: string) as shape Answer
  url "https://data.example.test/saved"
  method "POST"
  header "X-Note" "{{q}}"
  body json

component App
  state q = "fine"
  resource first = readFirst("one") as shape Answer
  resource second = readSecond() as shape Answer
  mutation saved as shape Answer{mode} refreshes first
  action sendOne
    send saved = save(q)
  action breakIt
    q = "a\nb"
  action mend
    q = "fine"
  view
    column
      text `${{first.count}} ${{pending(first)}} ${{failed(first)}}` testId="first"
      text `${{pending(saved)}} ${{failed(saved)}}` testId="saved"
      button "Send" press=sendOne testId="send" width=96
      button "Break" press=breakIt testId="break" width=96
      button "Mend" press=mend testId="mend" width=96
"#
    );
    compile(
        &format!("assembly{}", if mode.is_empty() { " newest" } else { mode }),
        &source,
        plans::Kind::Mutation,
    )
}

fn assembly_schedules() -> Vec<(&'static str, Vec<Input>)> {
    use Answer::*;
    use Input::*;
    vec![
        (
            "alone",
            vec![Press("break"), Press("send"), Drain(false, Value(1))],
        ),
        (
            "settled-first",
            vec![
                Drain(false, Value(1)),
                Press("break"),
                Press("send"),
                Drain(false, Value(2)),
            ],
        ),
        (
            "while-in-flight",
            vec![
                Press("send"),
                Press("break"),
                Press("send"),
                Drain(false, Value(3)),
            ],
        ),
        (
            "older-success-after",
            vec![
                Press("send"),
                Press("break"),
                Press("send"),
                Reply(2, Value(4)),
                Drain(false, Value(5)),
            ],
        ),
        (
            "while-queued",
            vec![
                Press("send"),
                Press("send"),
                Press("break"),
                Press("send"),
                Press("mend"),
                Drain(false, Value(6)),
            ],
        ),
        (
            "after-concluded",
            vec![
                Press("send"),
                Reply(2, Value(7)),
                Press("break"),
                Press("send"),
                Drain(false, Value(8)),
            ],
        ),
    ]
}

fn non_finite(app_source: bool) -> plans::Fixture {
    let source = format!(
        r#"{}
component App
  state big = 1e300
  state factor = 1
  resource first = readNumber(big * factor) as shape number
  action grow
    factor = 1e300
  action shrink
    factor = 2
{}  view
    column
      text `${{first}} ${{pending(first)}} ${{failed(first)}}` testId="first"
      button "Grow" press=grow testId="grow" width=96
      button "Shrink" press=shrink testId="shrink" width=96
      button "Send" press=sendIt testId="send" width=96
"#,
        if app_source {
            ""
        } else {
            "source readNumber(n: number) as shape number\n  url \"https://data.example.test/n/{n}\"\nsource saveNumber(n: number) as shape number\n  url \"https://data.example.test/save\"\n  method \"POST\"\n  body json\n"
        },
        if app_source {
            "  action sendIt\n    factor = 3\n"
        } else {
            "  mutation saved as shape number\n  action sendIt\n    send saved = saveNumber(big * 1e300)\n"
        }
    );
    let kind = if app_source {
        plans::Kind::Call
    } else {
        plans::Kind::Fetch
    };
    compile(
        if app_source {
            "non-finite call"
        } else {
            "non-finite fetch"
        },
        &source,
        kind,
    )
}

fn non_finite_schedules() -> Vec<(&'static str, Vec<Input>)> {
    use Answer::*;
    use Input::*;
    vec![
        (
            "grow",
            vec![Reply(0, Value(1)), Press("grow"), Drain(false, Value(2))],
        ),
        (
            "grow-send",
            vec![Reply(0, Value(1)), Press("send"), Observe],
        ),
        (
            "grow-pending",
            vec![Press("grow"), Press("shrink"), Drain(false, Value(3))],
        ),
    ]
}

fn graphql() -> plans::Fixture {
    compile(
        "graphql",
        include_str!("../../../../core-plan/tests/fixtures/declared-source.contract"),
        plans::Kind::Graphql,
    )
}

fn type_of(plan: &Plan, kind: TypeKind) -> TypesId {
    TypesId(
        plan.types
            .iter()
            .position(|row| row.kind == kind)
            .expect("a type of that kind") as u32,
    )
}

/// Inconsistent rows a delivered plan can carry, each valid alone.
fn inconsistent() -> Vec<plans::Fixture> {
    let mut out = Vec::new();
    let base = graphql().plan;
    let mut fewer = base.clone();
    fewer.resources[0].args.len = 0;
    out.push(rebuilt(
        "resource with fewer arguments",
        fewer,
        plans::Kind::Graphql,
    ));
    let mut retyped = base.clone();
    let number = type_of(&retyped, TypeKind::Number);
    retyped.resources[1].ty = number;
    out.push(rebuilt(
        "resource typed unlike its source",
        retyped,
        plans::Kind::Graphql,
    ));
    let mut wider = base.clone();
    let string = type_of(&wider, TypeKind::String);
    let params = wider.source_params.len() as u32;
    wider
        .source_params
        .push(exact_plan::SourceParamsRow { ty: string });
    let lookup = wider.sources[0].params;
    wider
        .source_params
        .push(exact_plan::SourceParamsRow { ty: string });
    wider.sources[0].params = exact_plan::SourceParamsRange {
        start: params,
        len: lookup.len + 1,
    };
    let copy = wider.source_params[lookup.start as usize].clone();
    wider.source_params[params as usize] = copy;
    out.push(rebuilt(
        "send with fewer arguments than its signature",
        wider,
        plans::Kind::Graphql,
    ));
    let mut narrow = base.clone();
    narrow.sources[0].params.len = 0;
    out.push(rebuilt(
        "send with more arguments than its signature",
        narrow,
        plans::Kind::Graphql,
    ));
    out
}

fn graphql_schedules() -> Vec<(&'static str, Vec<Input>)> {
    use Answer::*;
    use Input::*;
    let answer = Bytes(br#"{"data":{"answer":{"item":{"name":"graph","note":null},"count":7}}}"#);
    vec![
        ("pointer", vec![Reply(0, answer), Reply(1, answer)]),
        ("send", vec![Press("send"), Drain(false, answer)]),
        ("plain-number", vec![Reply(1, Bytes(b"5"))]),
    ]
}

/// A gate whose body is each kind of value: only `true` opens.
fn gates() -> Vec<plans::Fixture> {
    let source = format!(
        r#"{SHAPES}
component App
  state showing = true
  state label = "yes"
  state count = 1
  state zero = 0
  resource first = readFirst(label) when showing as shape Answer else empty(count=8)
  resource second = readSecond() as shape Answer
  action hide
    showing = false
  view
    column
      text `${{first.count}} ${{pending(first)}} ${{failed(first)}} ${{count}} ${{zero}}` testId="first"
      text `${{second.count}}` testId="second"
      button "Hide" press=hide testId="hide" width=96
"#
    );
    let base = compile("gate", &source, plans::Kind::Fetch).plan;
    let first = base.resources[0].clone();
    let label_arg = first.args.start;
    let mut out = Vec::new();
    out.push(rebuilt("gate true", base.clone(), plans::Kind::Fetch));
    let mut string = base.clone();
    string.resources[0].gate.start = label_arg;
    out.push(rebuilt("gate string", string, plans::Kind::Fetch));
    out
}

fn gate_schedules() -> Vec<(&'static str, Vec<Input>)> {
    use Answer::*;
    use Input::*;
    vec![
        ("open", vec![Drain(false, Value(1))]),
        ("hide", vec![Press("hide"), Drain(false, Value(2))]),
    ]
}

fn agreement(
    fixtures: Vec<plans::Fixture>,
    schedules: fn() -> Vec<(&'static str, Vec<Input>)>,
) -> Vec<String> {
    let mut lines = Vec::new();
    for fixture in &fixtures {
        let admitted = exact_core_link::admit(&fixture.plan)
            .unwrap()
            .missing
            .is_empty();
        let opens =
            |plan: &Plan| reference_host(plan).is_ok_and(|mut host| host.engine.open("/").is_ok());
        if admitted && !opens(&fixture.plan) {
            let line = format!(
                "{}\t*\tdiffers\tthe current engine refuses to open it; the core admits it",
                fixture.name
            );
            println!("{line}");
            lines.push(line);
            continue;
        }
        for (label, steps) in schedules() {
            let line = match run_named(fixture, label, &steps, true, strict::Seed::None) {
                Ran::Refused(keys) => {
                    format!("{}\t{label}\trefused {}", fixture.name, keys.join(" "))
                }
                Ran::Class(class, detail) => format!(
                    "{}\t{label}\t{class}{}",
                    fixture.name,
                    detail.map(|d| format!("\t{d}")).unwrap_or_default()
                ),
                Ran::Summary(_) => unreachable!(),
            };
            println!("{line}");
            lines.push(line);
        }
    }
    lines
}

fn each_agrees(lines: &[String]) {
    let bad: Vec<_> = lines
        .iter()
        .filter(|line| {
            // A scene of several measured texts may sum their units.
            let held = |c: &str| c == "equal" || c == "unit" || c.starts_with("refused ");
            !line.split('\t').nth(2).is_some_and(held) && !line.ends_with(coordinate::SUMMED)
        })
        .collect();
    assert!(
        bad.is_empty(),
        "{} differ:\n{}",
        bad.len(),
        bad.iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn resource_and_mutation_reads_agree_in_every_scope() {
    let lines = agreement(vec![scopes()], scope_schedules);
    assert!(
        lines.iter().all(|l| !l.contains("\trefused")),
        "the scope plan is admitted"
    );
    each_agrees(&lines);
}

#[test]
fn a_send_that_cannot_be_assembled_agrees_in_every_mode() {
    let lines = agreement(
        vec![assembly(""), assembly(" queue"), assembly(" parallel")],
        assembly_schedules,
    );
    assert!(
        lines.iter().all(|l| !l.contains("\trefused")),
        "the assembly plans are admitted"
    );
    each_agrees(&lines);
}

#[test]
fn non_finite_arguments_agree() {
    each_agrees(&agreement(
        vec![non_finite(true), non_finite(false)],
        non_finite_schedules,
    ));
}

#[test]
fn inconsistent_signatures_agree_or_are_refused() {
    each_agrees(&agreement(inconsistent(), graphql_schedules));
}

#[test]
fn a_gate_opens_only_for_true() {
    each_agrees(&agreement(gates(), gate_schedules));
}

/// A record chain thousands deep and a type graph whose expansion doubles per level:
/// the core refuses each by key at admission, on a small stack, and opens nothing.
#[test]
fn deep_and_exponential_types_are_refused_by_key() {
    for (name, deep) in [
        ("deep record chain", true),
        ("exponential record graph", false),
    ] {
        let mut plan = graphql().plan;
        let number = type_of(&plan, TypeKind::Number);
        let field_name = plan.fields[0].name;
        let levels = if deep { 5000 } else { 64 };
        let first = plan.types.len() as u32;
        let width = if deep { 1 } else { 2 };
        for level in 0..levels {
            let next = if level + 1 == levels {
                number
            } else {
                TypesId(first + level + 1)
            };
            let start = plan.fields.len() as u32;
            for _ in 0..width {
                plan.fields.push(FieldsRow {
                    name: field_name,
                    ty: next,
                });
            }
            plan.types.push(TypesRow {
                kind: TypeKind::Record,
                elem: None,
                fields: FieldsRange { start, len: width },
                name: exact_plan::StrId(0),
            });
        }
        let head = TypesId(first);
        let second = plan.resources[1].source;
        let source = plan.sources.iter().position(|s| s.name == second).unwrap();
        plan.sources[source].ty = head;
        plan.resources[1].ty = head;
        plan.resources[1].placeholder_value = Default::default();
        let Ok(plan) = Plan::decode(&plan.encode()) else {
            println!("{name}: the plan decoder refuses it");
            continue;
        };
        let outcome = std::thread::Builder::new()
            .stack_size(256 << 10)
            .spawn(move || {
                let missing = exact_core_link::admit(&plan).unwrap().missing;
                let opened = CoreEngine::new(&plan, 7, measured()).map(|mut engine| {
                    let _ = engine.open("/");
                    engine.take_work().len()
                });
                (missing.keys().cloned().collect::<Vec<_>>(), opened.is_ok())
            })
            .unwrap()
            .join()
            .expect("admission and open finish on a small stack");
        println!(
            "{name}: refused {:?}, engine opened {}",
            outcome.0, outcome.1
        );
        assert!(!outcome.0.is_empty(), "{name} is refused by key");
        assert!(!outcome.1, "{name}: the engine refuses to open it");
    }
}

#[test]
#[ignore = "prints one hostile schedule as the current engine observes it"]
fn print_assembly_schedule() {
    let mode = std::env::var("EXACT_PRINT_MODE").unwrap_or_default();
    let which = std::env::var("EXACT_PRINT_SCHEDULE").unwrap_or_else(|_| "alone".into());
    let fixture = assembly(&mode);
    for (label, steps) in assembly_schedules()
        .into_iter()
        .filter(|(l, _)| *l == which)
    {
        let mut carrier = Carrier::new(reference_host(&fixture.plan).unwrap(), |_| Vec::new());
        let mut core = Carrier::new(hosts(&fixture.plan, false).unwrap().0, Calls::take_calls);
        let mut inputs: Vec<Input> = std::iter::once(Input::Open("/")).chain(steps).collect();
        inputs.reverse();
        while let Some(input) = inputs.pop() {
            if let Input::Drain(_, answer) = input {
                if let Some(next) = carrier.next(false) {
                    inputs.push(input);
                    inputs.push(Input::Reply(next, answer));
                }
                continue;
            }
            let a = carrier.receipt(&input);
            let b = core.receipt(&input);
            let short = |r: &Receipt| {
                format!(
                    "{:?} rel={:?} can={:?} turns={:?} text={:?}",
                    r.outcome,
                    r.releases
                        .iter()
                        .map(|r| (
                            r.ticket(),
                            match r {
                                Release::Http(w) => w.target.clone(),
                                Release::Call(c) => c.target.clone(),
                            }
                        ))
                        .collect::<Vec<_>>(),
                    r.cancelled,
                    r.turns
                        .iter()
                        .map(|t| (&t.writes, &t.released, &t.cancelled))
                        .collect::<Vec<_>>(),
                    r.texts.get(&1)
                )
            };
            println!(
                "{label} {input:?}\n  current {}\n  core    {}",
                short(&a),
                short(&b)
            );
        }
    }
}

/// A reply whose commit a reader refuses: the ticket is spent in both engines, and
/// what the failure settles is observed after the delivery and after the next turn.
fn refused_commit(http: bool) -> plans::Fixture {
    let source = format!(
        r#"{}component App
  resource answer = read() as shape number
  derive level = answer * 3e307
  state touched = 0
  action retry
    refresh answer
  action touch
    touched = touched + 1
  view
    column
      text `number ${{answer}} ${{level}}` testId="answer"
      text `${{pending(answer)}} ${{failed(answer)}} ${{touched}}` testId="phase"
      button "Retry" press=retry width=96 testId="retry"
      button "Touch" press=touch width=96 testId="touch"
"#,
        if http {
            "source read() as shape number\n  url \"https://data.example.test/n\"\n"
        } else {
            ""
        }
    );
    let kind = if http {
        plans::Kind::Fetch
    } else {
        plans::Kind::Call
    };
    compile(
        if http {
            "refused commit fetch"
        } else {
            "refused commit call"
        },
        &source,
        kind,
    )
}

fn refused_commit_schedules() -> Vec<(&'static str, Vec<Input>)> {
    use Answer::*;
    use Input::*;
    vec![
        ("refused", vec![Reply(0, Value(7)), Observe]),
        (
            "refused-then-touch",
            vec![Reply(0, Value(7)), Press("touch")],
        ),
        (
            "refused-then-retry",
            vec![Reply(0, Value(7)), Press("retry"), Reply(1, Value(2))],
        ),
    ]
}

fn refused_fetch_schedules() -> Vec<(&'static str, Vec<Input>)> {
    use Answer::*;
    use Input::*;
    vec![
        ("refused", vec![Reply(0, Bytes(b"7")), Observe]),
        (
            "refused-then-touch",
            vec![Reply(0, Bytes(b"7")), Press("touch")],
        ),
        (
            "refused-then-retry",
            vec![Reply(0, Bytes(b"7")), Press("retry"), Reply(1, Bytes(b"2"))],
        ),
    ]
}

#[test]
fn a_refused_commit_agrees() {
    let mut lines = agreement(vec![refused_commit(false)], refused_commit_schedules);
    lines.extend(agreement(
        vec![refused_commit(true)],
        refused_fetch_schedules,
    ));
    each_agrees(&lines);
}

#[test]
#[ignore = "prints a refused commit as each current engine observes it"]
fn print_refused_commit() {
    for http in [false, true] {
        let fixture = refused_commit(http);
        let answer = if http {
            Answer::Bytes(b"7")
        } else {
            Answer::Value(7)
        };
        let steps = [
            Input::Open("/"),
            Input::Reply(0, answer),
            Input::Press("touch"),
        ];
        let mut texts = Vec::new();
        if http {
            let mut c = Carrier::new(reference_host(&fixture.plan).unwrap(), |_| Vec::new());
            for input in &steps {
                let r = c.receipt(input);
                texts.push(format!(
                    "{:?} {:?} {:?}",
                    r.outcome,
                    r.texts.get(&3),
                    r.turns
                        .iter()
                        .map(|t| (&t.writes, t.verdict))
                        .collect::<Vec<_>>()
                ));
            }
        } else {
            let mut c = calling_carrier(&fixture, false)();
            for input in &steps {
                let r = c.receipt(input);
                texts.push(format!(
                    "{:?} {:?} {:?}",
                    r.outcome,
                    r.texts.get(&3),
                    r.turns
                        .iter()
                        .map(|t| (&t.writes, t.verdict))
                        .collect::<Vec<_>>()
                ));
            }
        }
        println!("http={http}\n  {}", texts.join("\n  "));
    }
}
