//! Draw request and collection edits independently. Both hosts take and acknowledge a
//! frame after every input, including a late or duplicate answer.
use super::*;

const MATCH: &str = r#"
component App
  state ids = ["a", "b"]
  state query = 1
  state enabled = true
  resource result = read(query) when enabled as shape number else empty()
  derive shown = enabled and not failed(result) ? some(result) : none
  action add
    ids = ["a", "b", "c"]
  action remove
    ids = ["b"]
  action move
    ids = ["c", "b", "a"]
  action change
    query = query + 1
  action toggle
    enabled = not enabled
  action retry
    refresh result
  view
    column
      text `${pending(result)} ${failed(result)}` height=24
      match shown
        case some(n)
          text `${ids.join(",")}=${n}` height=24
        case none
          text `${ids.join(",")}?` height=24
      button "Add" press=add testId="add" width=96 height=32
      button "Remove" press=remove testId="remove" width=96 height=32
      button "Move" press=move testId="move" width=96 height=32
      button "Change" press=change testId="change" width=96 height=32
      button "Toggle" press=toggle testId="toggle" width=96 height=32
      button "Retry" press=retry testId="retry" width=96 height=32
"#;

fn fixture(source: &str) -> plans::Fixture {
    let plan = contract::compile(source).unwrap();
    plans::Fixture {
        name: "request match".into(),
        plan: Plan::decode(&plan.encode()).unwrap(),
        kind: plans::Kind::Call,
    }
}

fn compare(f: &plans::Fixture, sequence: &[Input], seed: strict::Seed) -> Result<(), String> {
    match run_named(f, "requests", sequence, true, seed) {
        Ran::Class("equal", None) => Ok(()),
        Ran::Class(class, detail) => Err(format!("{class} {detail:?}")),
        Ran::Refused(keys) => Err(keys.join(" ")),
        Ran::Summary(_) => unreachable!(),
    }
}

#[test]
fn request_matches_agree_after_each_reply_retry_and_collection_edit() {
    use Answer::{CallFailure, Value};
    use Input::{Drain, Press, Reply};
    let f = fixture(MATCH);
    let fail = CallFailure(CallFailureKind::Unavailable);
    let focused = [
        Reply(0, Value(1)),
        Press("retry"),
        Reply(1, fail),
        Press("retry"),
        Reply(2, Value(2)),
        Press("change"),
        Press("change"),
        Reply(3, Value(3)),
        Press("toggle"),
        Reply(4, Value(4)),
        Press("toggle"),
        Drain(false, Value(5)),
        Press("add"),
        Press("move"),
        Press("remove"),
    ];
    compare(&f, &focused, strict::Seed::None).unwrap();
    assert!(compare(&f, &focused, strict::Seed::TallerText).is_err());
    let payloads = [Reply(0, Value(1)), Press("retry"), Reply(1, Value(2))];
    compare(&f, &payloads, strict::Seed::None).unwrap();
    assert!(compare(&f, &payloads, strict::Seed::ExchangeReplies).is_err());
    for seed in 0..64 {
        let mut rng = contract_difftest::rng::Rng::new(seed + 1);
        let mut steps = Vec::new();
        for _ in 0..24 {
            steps.push(match rng.range(0, 10) {
                0 => Press("add"),
                1 => Press("remove"),
                2 => Press("move"),
                3 => Press("change"),
                4 => Press("toggle"),
                5 => Press("retry"),
                6 => Reply(0, Value(9)),
                7 => Drain(false, fail),
                _ => Drain(true, Value(rng.range(1, 200) as u8)),
            });
        }
        compare(&f, &steps, strict::Seed::None)
            .unwrap_or_else(|e| panic!("draw {seed} {steps:?}: {e}"));
    }
}

#[test]
fn a_handler_reads_both_captured_match_payloads_after_a_refresh() {
    let source = MATCH
        .replace(
            "  action add",
            "  state chosen = 0\n  action choose(n: number)\n    chosen = n\n  action add",
        )
        .replace(
            "      match shown",
            "      text chosen.toString() testId=\"chosen\" height=24\n      match shown",
        )
        .replace(
            r#"          text `${ids.join(",")}=${n}` height=24"#,
            r#"          column
            match (n > 0 ? some(n + 10) : none)
              case some(inner)
                button "Choose" press=choose(n + inner) testId="choose" width=96 height=32
              case none
                text "empty" height=24"#,
        );
    let f = fixture(&source);
    let steps = [
        Input::Reply(0, Answer::Value(4)),
        Input::Press("choose"),
        Input::Press("retry"),
        Input::Reply(1, Answer::Value(7)),
        Input::Press("choose"),
        Input::Press("toggle"),
        Input::Press("toggle"),
        Input::Reply(2, Answer::Value(9)),
        Input::Press("choose"),
    ];
    let mut host = calling_carrier(&f)();
    step(&mut host, Input::Open("/"));
    let mut expected = ["18", "24", "28"].into_iter();
    for input in &steps {
        step(&mut host, input.clone());
        if matches!(input, Input::Press("choose")) {
            assert_eq!(visible(&mut host, "chosen").as_deref(), expected.next());
        }
    }
    compare(&f, &steps, strict::Seed::None).unwrap();
}

/// A switch can reuse either of two acknowledged rows with different generations.
#[test]
fn match_arms_and_keyed_rows_agree_on_public_generations() {
    let source = MATCH.replace(
        "      button \"Add\"",
        "      for id in ids key=id\n        text id height=24\n      button \"Add\"",
    );
    let source = source.replace("  action add", "  action swap\n    ids = enabled ? [\"c\",\"d\"] : [\"a\",\"b\"]\n    enabled = not enabled\n  action add")
        .replace("      button \"Add\"", "      button \"Swap\" press=swap testId=\"swap\" width=96 height=32\n      button \"Add\"");
    let f = fixture(&source);
    let steps = ["remove", "add", "remove", "toggle"].map(Input::Press);
    compare(&f, &steps, strict::Seed::None).unwrap();
    assert!(compare(&f, &steps, strict::Seed::OldGeneration).is_err());
    let simultaneous = ["swap", "swap", "swap"].map(Input::Press);
    compare(&f, &simultaneous, strict::Seed::None).unwrap();
    for seed in 1..=64 {
        let mut rng = contract_difftest::rng::Rng::new(seed);
        let mut steps = Vec::new();
        for _ in 0..24 {
            steps.push(match rng.range(0, 10) {
                0 => Input::Press("add"),
                1 => Input::Press("remove"),
                2 => Input::Press("move"),
                3 => Input::Press("toggle"),
                4 => Input::Press("retry"),
                5 => Input::Press("change"),
                6 => Input::Drain(false, Answer::CallFailure(CallFailureKind::Unavailable)),
                7 => Input::Press("swap"),
                _ => Input::Drain(false, Answer::Value(7)),
            });
        }
        compare(&f, &steps, strict::Seed::None)
            .unwrap_or_else(|e| panic!("draw {seed} {steps:?}: {e}"));
    }
}

fn app(path: &str) -> Plan {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/web-fixture");
    contract::compile_path(&dir.join(path)).unwrap()
}

fn visible<E: Engine + Deadlines>(host: &mut Carrier<E>, id: &str) -> Option<String> {
    let Ok(Answered::Node(Some(node))) =
        host.host.engine.sync(Question::Find { test_id: id.into() })
    else {
        return None;
    };
    let Ok(Answered::Texts(texts)) = host.host.engine.sync(Question::Text { node }) else {
        return None;
    };
    Some(texts.concat())
}

fn current(plan: &Plan) -> Carrier<Interim> {
    Carrier::new(reference_host(plan).unwrap(), |_| Vec::new())
}

fn step<E: Engine + Deadlines>(host: &mut Carrier<E>, input: Input) -> Receipt {
    let receipt = host.receipt(&input);
    assert!(
        matches!(receipt.revision, Ok(None | Some(Verdict::Accepted))),
        "{input:?} {:?}",
        receipt.revision
    );
    match &receipt.outcome {
        Outcome::Press(outcome) => assert_eq!(*outcome, Ok((Verdict::Queued, Verdict::Accepted))),
        Outcome::Open(outcome) => assert!(outcome.is_ok(), "{outcome:?}"),
        _ => {}
    }
    receipt
}

#[test]
fn the_current_engine_exposes_resource_and_mutation_failure_records_until_retry() {
    use Input::{Open, Press, Reply};
    let failed = Answer::Failure(FailureKind::Timeout);
    for (entry, key, initial, retry) in [
        (
            "requests/scalar.contract",
            "opcode.FailureResource",
            "none",
            "save",
        ),
        (
            "requests/app.contract",
            "opcode.FailureMutation",
            "",
            "save",
        ),
    ] {
        let p = app(entry);
        let resource = key.ends_with("Resource");
        assert!(!exact_core_link::admit(&p)
            .unwrap()
            .missing
            .contains_key(key));
        let mut host = current(&p);
        step(&mut host, Open("/"));
        assert_eq!(visible(&mut host, "failure").as_deref(), Some(initial));
        if !resource {
            step(&mut host, Press("save"));
        }
        let ticket = usize::from(!resource);
        let r = step(&mut host, Reply(ticket, failed));
        assert_eq!(r.outcome, Outcome::Delivery(Verdict::Accepted));
        assert_eq!(
            visible(&mut host, "failure").as_deref(),
            Some("fixture failure")
        );
        step(&mut host, Press(retry));
        if resource {
            step(&mut host, Reply(1, Answer::Bytes(br#"{"title":"saved"}"#)));
        }
        assert_eq!(visible(&mut host, "failure").as_deref(), Some(initial));
        let answer = if resource {
            Answer::Bytes(br#"[{"title":"again"}]"#)
        } else {
            Answer::Bytes(br#"{"data":{"answer":{"title":"again"}}}"#)
        };
        let next = host.issued.len() - 1;
        assert_eq!(
            step(&mut host, Reply(next, answer)).outcome,
            Outcome::Delivery(Verdict::Accepted)
        );
        assert_eq!(visible(&mut host, "failure").as_deref(), Some(initial));
    }
}

#[test]
fn a_request_rendered_route_opens_pending_then_publishes_its_answer() {
    let p = app("delivery-turn/startup/app.contract");
    assert!(exact_core_link::admit(&p)
        .unwrap()
        .missing
        .contains_key("routes.render.request"));
    let mut host = current(&p);
    let at = "/arrivals/7";
    let opened = step(&mut host, Input::Open(at));
    assert_eq!(opened.url, at);
    assert!(matches!(&opened.releases[..], [Release::Http(w)] if w.url.ends_with("/arrival/7")));
    assert!(visible(&mut host, "row-7").is_none());
    step(
        &mut host,
        Input::Reply(0, Answer::Failure(FailureKind::Network)),
    );
    assert!(visible(&mut host, "retry").is_some());
    step(&mut host, Input::Press("retry"));
    let data = Answer::Bytes(br#"{"rows":[{"id":7,"label":"arrived"}]}"#);
    let received = step(&mut host, Input::Reply(1, data));
    assert_eq!(received.url, at);
    assert!(visible(&mut host, "row-7").unwrap().contains("arrived"));
}

/// The interactive part of a served route. Page admission additionally requires the
/// server to produce the initial document and its resumable checkpoint.
#[test]
fn the_arrival_client_still_has_a_hit_difference_without_its_page_policy() {
    use Input::{Drain, Open, Reply};
    let mut plan = app("delivery-turn/startup/app.contract");
    for route in &mut plan.routes {
        if route.render == exact_plan::RenderPolicy::Request {
            route.render = exact_plan::RenderPolicy::Client;
        }
    }
    let fixture = plans::Fixture {
        name: "arrival client".into(),
        plan,
        kind: plans::Kind::CatalogueRoute,
    };
    let answer = Answer::Bytes(br#"{"rows":[{"id":7,"label":"arrived"}]}"#);
    let at = "/arrivals/7";
    let away = [
        Open(at),
        Open("/other"),
        Reply(1, answer),
        Open(at),
        Drain(false, answer),
    ];
    let Ran::Class("differs", Some(detail)) =
        run_named(&fixture, "client", &away, true, strict::Seed::None)
    else {
        panic!("the full client comparison changed");
    };
    assert!(
        detail.contains("hit around control 230: core selects 0") && detail.contains("interim 230"),
        "{detail}"
    );
}

#[test]
fn a_list_resource_asks_per_key_and_keeps_moved_and_pending_answers() {
    use Input::{Open, Press, Reply};
    let source = include_str!("../../../../../apps/web-fixture/src3-items/app.contract")
        .replace("  action remove", "  action move\n    ids = [\"b\", \"a\"]\n  action remove")
        .replace("      button press=remove", "      button press=move testId=\"move\"\n        text \"Move\"\n      button press=remove");
    let p = contract::compile(&source).unwrap();
    let missing = exact_core_link::admit(&p).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}");
    assert!(!missing.contains_key("resources.signature"), "{missing:?}");
    let mut host = current(&p);
    let opened = step(&mut host, Open("/"));
    assert!(
        matches!(&opened.releases[..], [Release::Http(a), Release::Http(b)] if a.url.ends_with("/a") && b.url.ends_with("/b"))
    );
    let waiting = |host: &mut Carrier<Interim>| visible(host, "pending").unwrap();
    assert_eq!(waiting(&mut host), "true");
    let answer = Answer::Bytes(br#""B""#);
    step(&mut host, Reply(1, answer));
    assert_eq!(visible(&mut host, "answers").unwrap(), ",B");
    let moved = step(&mut host, Press("move"));
    assert!(moved.releases.is_empty() && moved.cancelled.is_empty());
    assert_eq!(visible(&mut host, "answers").unwrap(), "B,");
    let removed = step(&mut host, Press("remove"));
    assert_eq!(removed.cancelled, [opened.releases[0].ticket()]);
    assert_eq!(
        step(&mut host, Reply(0, answer)).outcome,
        Outcome::Delivery(Verdict::Cancelled)
    );
    assert_eq!(waiting(&mut host), "false");
    assert_eq!(step(&mut host, Press("restore")).releases.len(), 1);
    step(&mut host, Reply(2, Answer::Failure(FailureKind::Network)));
    assert_eq!(visible(&mut host, "failed").unwrap(), "true");
    let refreshed = step(&mut host, Press("refresh"));
    assert_eq!(refreshed.releases.len(), 2);
    for index in 3..5 {
        step(&mut host, Reply(index, answer));
    }
    assert_eq!(visible(&mut host, "answers").unwrap(), "B,B");
    assert_eq!(visible(&mut host, "failed").unwrap(), "false");
}

#[test]
fn the_viewport_answers_each_destinations_fields_at_open_and_resize() {
    let sample = r#"shape Full
  width: number
  height: number
  devicePosture: string
  horizontalViewportSegments: number
shape Pane
  width: number
  height: number
  horizontalViewportSegments: number
component App
  resource full = exactViewport() as shape Full
  resource pane = exactViewport() as shape Pane
  view
    column
      text `${full.devicePosture} ${full.horizontalViewportSegments}` testId="full"
      text `${pane.width} ${pane.height} ${pane.horizontalViewportSegments}` testId="pane"
"#;
    let unsupported = contract::compile(&sample.replace("devicePosture", "notViewport")).unwrap();
    assert!(exact_core_link::admit(&unsupported)
        .unwrap()
        .missing
        .contains_key("resources.viewport-fields"));
    let sample = contract::compile(sample).unwrap();
    assert!(exact_core_link::admit(&sample).unwrap().missing.is_empty());
    let mut host = current(&sample);
    step(&mut host, Input::Open("/"));
    assert_eq!(visible(&mut host, "full").as_deref(), Some("continuous 1"));
    assert_eq!(visible(&mut host, "pane").as_deref(), Some("320 640 1"));
    assert_eq!(
        host.host.engine.resize(Viewport {
            width: 800.,
            ..VIEWPORT
        }),
        Verdict::Accepted
    );
    assert_eq!(visible(&mut host, "pane").as_deref(), Some("800 640 1"));

    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/duo-lab/app.contract");
    let p = contract::compile_path(&dir).unwrap();
    let mut narrower = 0;
    for r in &p.resources {
        let source = p.sources.iter().find(|s| s.name == r.source).unwrap();
        if source.ty != r.ty && r.each.len == 0 {
            let fields = |ty| {
                p.type_(ty)
                    .fields
                    .iter()
                    .map(|id| p.str(p.field(id).name))
                    .collect::<Vec<_>>()
            };
            assert_eq!(p.str(source.name), "exactViewport");
            let mut projected = fields(source.ty);
            assert_eq!(projected.remove(2), "devicePosture");
            assert_eq!(projected, fields(r.ty));
            narrower += 1;
        }
    }
    assert_eq!(narrower, 2);
    let missing = exact_core_link::admit(&p).unwrap().missing;
    assert!(
        !missing.contains_key("resources.signature")
            && !missing.contains_key("resources.viewport-fields")
    );
}

#[test]
fn mutation_failure_records_agree_after_replacement_and_retry() {
    use Input::{Drain, Press, Reply};
    let source = r#"source write() as shape number
  url "https://requests.example/write"
  method "POST"
component App
  mutation saved as shape number
  action save
    send saved = write()
  view
    column
      text (match failure(saved) { case some(f) => `${f.code}=${f.message}/${f.reason}`, case none => "none" }) height=32
      button "Save" press=save testId="save" width=96 height=32
"#;
    for mode in ["", " parallel", " queue"] {
        let source = source.replace(
            "mutation saved as shape number",
            &format!("mutation saved as shape number{mode}"),
        );
        let f = fixture(&source);
        let generated = exact_core_link::emit(&f.plan).unwrap();
        assert!(generated.contains("exact_core_fetch::FAILURE_RECORDS"));
        let fail = Answer::Failure(FailureKind::Timeout);
        let ok = Answer::Bytes(b"42");
        let fixed = [
            Press("save"),
            Press("save"),
            Reply(0, ok),
            Reply(1, fail),
            Press("save"),
            Reply(2, ok),
        ];
        if mode == " parallel" {
            compare(
                &f,
                &[Press("save"), Press("save"), Reply(1, fail), Reply(0, ok)],
                strict::Seed::None,
            )
            .unwrap();
        }

        compare(&f, &fixed, strict::Seed::None).unwrap();
        assert!(compare(&f, &fixed, strict::Seed::ChangeFailure).is_err());
        for seed in 1..=64 {
            let mut rng = contract_difftest::rng::Rng::new(seed);
            let mut steps = Vec::new();
            for _ in 0..24 {
                steps.push(match rng.range(0, 7) {
                    0..=2 => Press("save"),
                    3 => Drain(false, fail),
                    4 => Drain(false, Answer::Status),
                    5 => Drain(true, Answer::Mistyped),
                    _ => Drain(true, ok),
                });
            }
            compare(&f, &steps, strict::Seed::None)
                .unwrap_or_else(|e| panic!("draw {seed} {steps:?}: {e}"));
        }
    }
}

#[test]
fn a_refused_mutation_settlement_keeps_the_typed_cause_until_assignment() {
    let source = r#"component App
  mutation saved as shape number
  derive level = (match saved { case some(n) => n, case none => 0 }) * 3e307
  action save
    send saved = write()
  action clear
    saved = none
  view
    column
      text (match failure(saved) { case some(f) => f.message, case none => "none" }) height=32
      text level.toString() height=32
      button "Save" press=save testId="save" width=96 height=32
      button "Clear" press=clear testId="clear" width=96 height=32
"#;
    let f = fixture(source);
    compare(
        &f,
        &[
            Input::Press("save"),
            Input::Reply(0, Answer::Value(7)),
            Input::Press("clear"),
            Input::Press("save"),
            Input::Reply(1, Answer::Value(3)),
        ],
        strict::Seed::None,
    )
    .unwrap();
}

#[test]
fn keyed_requests_agree_through_replacement_order_changes_and_late_delivery() {
    use Input::{Drain, Press, Reply};
    let f = fixture(
        r#"source read(id: string) as shape string
  url "https://items.example/{id}"
component App
  state ids = ["a","b"]
  state suffix = ""
  resource answers = read(id + suffix) for id in ids as shape string
  action add
    ids = ["a","b","c","b"]
  action remove
    ids = ["b"]
  action reorder
    ids = ["b","a"]
  action change
    suffix = suffix + "x"
  action retry
    refresh answers
  view
    column
      text answers.join(",") height=24
      text `${pending(answers)}/${failed(answers)}` height=24
      button "Add" press=add testId="add" width=96 height=32
      button "Remove" press=remove testId="remove" width=96 height=32
      button "Move" press=reorder testId="move" width=96 height=32
      button "Change" press=change testId="change" width=96 height=32
      button "Retry" press=retry testId="retry" width=96 height=32
"#,
    );
    let ok = Answer::Bytes(br#""answer""#);
    let fail = Answer::Failure(FailureKind::Refused);
    let fixed = [
        Reply(1, ok),
        Press("move"),
        Press("remove"),
        Reply(0, ok),
        Press("add"),
        Press("change"),
        Reply(2, fail),
        Drain(true, fail),
        Press("retry"),
        Drain(false, ok),
    ];
    compare(&f, &fixed, strict::Seed::None).unwrap();
    assert!(compare(&f, &fixed, strict::Seed::DropCancellation).is_err());
    for seed in 1..=64 {
        let mut rng = contract_difftest::rng::Rng::new(seed);
        let mut steps = Vec::new();
        for _ in 0..24 {
            steps.push(match rng.range(0, 9) {
                0 => Press("add"),
                1 => Press("remove"),
                2 => Press("move"),
                3 => Press("change"),
                4 => Press("retry"),
                5 => Reply(0, ok),
                6 => Drain(true, fail),
                _ => Drain(false, ok),
            });
        }
        compare(&f, &steps, strict::Seed::None)
            .unwrap_or_else(|e| panic!("draw {seed} {steps:?}: {e}"));
    }
}

pub(super) fn authored_schedules(name: &str) -> Option<Vec<(&'static str, Vec<Input>)>> {
    use Input::{Drain, Open, Press, Reply};
    let text = Answer::Bytes(br#""answer""#);
    let fail = Answer::Failure(FailureKind::Network);
    match name {
        "web-fixture/counter/app" => Some(vec![(
            "reopen-counter",
            vec![
                Open("/counter"),
                Press("counter-increment"),
                Open("/"),
                Open("/counter"),
            ],
        )]),
        "web-fixture/layout-defaults/app" => Some(vec![(
            "rebuild-after-edit",
            vec![
                Input::Type("change", "First"),
                Open("/rebuilt"),
                Input::Type("resize", "64"),
                Open("/"),
            ],
        )]),
        "web-fixture/routes/navigate/app" => Some(vec![(
            "deep-link-and-return",
            vec![Open("/items/7"), Open("/about"), Open("/")],
        )]),
        "web-fixture/turn-shop/push-retained/app" => Some(vec![(
            "edit-and-revisit",
            vec![
                Input::Type("note-1", "kept"),
                Press("row-1"),
                Open("/other"),
                Open("/detail/1"),
                Open("/"),
            ],
        )]),
        "web-fixture/turn-startup/independent/app" => Some(vec![(
            "edit-beside-a-tab",
            vec![Press("away"), Press("change-siblings"), Press("home")],
        )]),
        "web-fixture/turn-startup/owned-visit/app" => Some(vec![(
            "choose-and-revisit",
            vec![
                Press("open-a"),
                Press("choose-a"),
                Open("/away"),
                Press("open-b"),
                Press("choose-b"),
            ],
        )]),
        "web-fixture/reach/app" => {
            let page = Answer::Bytes(br#"[{"id":"a","title":"first","final":false},{"id":"b","title":"last","final":true}]"#);
            Some(vec![
                ("first-page", vec![Reply(0, page)]),
                ("empty-page", vec![Reply(0, Answer::Bytes(b"[]"))]),
                ("failed-page", vec![Reply(0, fail)]),
                ("duplicate-page", vec![Reply(0, page), Reply(0, fail)]),
            ])
        }
        "web-fixture/routed-items/app" => {
            let header = Answer::Bytes(br#"{"value":"heading"}"#);
            let a = Answer::Bytes(br#"{"value":"first"}"#);
            let b = Answer::Bytes(br#"{"value":"second"}"#);
            Some(vec![
                (
                    "answer-members",
                    vec![Reply(0, header), Reply(1, a), Reply(2, b)],
                ),
                (
                    "remove-pending",
                    vec![Press("remove"), Reply(1, a), Reply(2, b), Reply(0, header)],
                ),
                (
                    "reload-members",
                    vec![
                        Reply(2, b),
                        Reply(1, a),
                        Reply(0, header),
                        Press("reload"),
                        Drain(true, fail),
                    ],
                ),
                (
                    "revisit-members",
                    vec![
                        Open("/other"),
                        Reply(2, b),
                        Open("/"),
                        Reply(1, a),
                        Reply(0, header),
                    ],
                ),
            ])
        }
        "web-fixture/feed/app" => {
            let rows = Answer::Bytes(br#"[{"id":"a","title":"A"},{"id":"b","title":"B"}]"#);
            let moved = Answer::Bytes(br#"[{"id":"b","title":"moved"},{"id":"c","title":"C"}]"#);
            Some(vec![
                (
                    "replace-rows",
                    vec![
                        Reply(0, rows),
                        Press("refresh"),
                        Reply(1, moved),
                        Press("refresh"),
                        Reply(2, fail),
                        Press("refresh"),
                        Reply(3, rows),
                    ],
                ),
                (
                    "gate-pending",
                    vec![
                        Press("toggle"),
                        Press("toggle"),
                        Reply(1, fail),
                        Press("toggle"),
                        Reply(2, rows),
                        Reply(0, moved),
                    ],
                ),
            ])
        }
        "web-fixture/sources/app" => {
            let nested = Answer::Bytes(br#"[{"number":7,"bool":true,"string":"row","optional":null,"list_option":["a"],"record_option":{"name":"kept"},"list":["b"],"record":{"name":"tag"}}]"#);
            Some(vec![
                ("nested-answer", vec![Reply(0, nested), Reply(0, fail)]),
                (
                    "field-failure",
                    vec![Reply(0, Answer::Bytes(br#"[{"number":"bad"}]"#))],
                ),
            ])
        }
        "web-fixture/saves/app" => {
            let list = Answer::Bytes(br#"[{"id":"a","title":"A"}]"#);
            let saved = Answer::Bytes(br#"{"id":"a","title":"saved"}"#);
            Some(vec![
                (
                    "queue-retry",
                    vec![
                        Reply(0, list),
                        Press("save"),
                        Press("save"),
                        Reply(1, fail),
                        Drain(false, saved),
                        Drain(false, list),
                    ],
                ),
                (
                    "assign-pending",
                    vec![
                        Press("save"),
                        Press("assign"),
                        Reply(1, saved),
                        Drain(false, list),
                    ],
                ),
            ])
        }
        "web-fixture/requests/scalar.contract" => {
            let saved = Answer::Bytes(br#"{"title":"saved"}"#);
            let loaded = Answer::Bytes(br#"[{"title":"received"}]"#);
            Some(vec![
                (
                    "failed-refresh",
                    vec![
                        Reply(0, fail),
                        Press("save"),
                        Reply(1, saved),
                        Reply(2, loaded),
                    ],
                ),
                (
                    "refresh-pending",
                    vec![
                        Press("save"),
                        Reply(1, saved),
                        Reply(0, fail),
                        Reply(2, Answer::Status),
                    ],
                ),
                (
                    "shape-retry",
                    vec![
                        Reply(0, Answer::Mistyped),
                        Press("save"),
                        Reply(1, saved),
                        Reply(2, loaded),
                    ],
                ),
            ])
        }
        "web-fixture/src3-items/app" => Some(vec![
            (
                "remove-pending",
                vec![
                    Reply(1, text),
                    Press("remove"),
                    Reply(0, fail),
                    Press("restore"),
                    Drain(false, text),
                ],
            ),
            (
                "retry",
                vec![Drain(true, fail), Press("refresh"), Drain(false, text)],
            ),
        ]),
        "web-fixture/turn-shop/back-members/app" => Some(vec![
            (
                "leave-pending",
                vec![
                    Press("home"),
                    Open("/other"),
                    Reply(0, text),
                    Open("/detail"),
                    Drain(false, text),
                ],
            ),
            (
                "answered-detail",
                vec![
                    Press("home"),
                    Drain(false, text),
                    Open("/"),
                    Open("/detail"),
                    Drain(true, fail),
                ],
            ),
        ]),
        "web-fixture/requests/app" | "web-fixture/requests/branches.contract" => {
            let answer = Answer::Bytes(br#"{"data":{"answer":{"title":"received"}}}"#);
            Some(vec![
                (
                    "read-save-refresh",
                    vec![Reply(0, answer), Press("save"), Drain(false, answer)],
                ),
                (
                    "failure-retry",
                    vec![
                        Press("save"),
                        Reply(1, Answer::Failure(FailureKind::Timeout)),
                        Press("save"),
                        Drain(true, answer),
                    ],
                ),
                (
                    "replacement",
                    vec![
                        Press("save"),
                        Press("save"),
                        Reply(1, fail),
                        Drain(false, answer),
                    ],
                ),
            ])
        }
        _ => None,
    }
}

#[test]
fn a_member_call_publishes_the_aggregate_write_in_list_order() {
    let source = r#"component App
  state keys = [1,2]
  resource answers = read(id) for id in keys as shape number
  action retry
    refresh answers
  view
    column
      text answers.join(",") height=24
      button "Retry" press=retry testId="retry" width=96 height=32
"#;
    let f = fixture(source);
    let steps = [
        Input::Reply(1, Answer::Value(7)),
        Input::Reply(0, Answer::CallFailure(CallFailureKind::Unavailable)),
        Input::Press("retry"),
        Input::Drain(false, Answer::Value(8)),
    ];
    compare(&f, &steps, strict::Seed::None).unwrap();
    assert!(compare(&f, &steps, strict::Seed::ExchangeReplies).is_err());
}

#[test]
fn routed_member_requests_cancel_on_exit_and_reopen_from_the_new_visit() {
    use Input::{Drain, Open, Reply};
    let f = fixture(
        r#"routes nav
  home "/"
    detail "/detail"
source read(id: string) as shape number
  url "https://items.example/{id}"
component App
  derive ids = top(nav).name == "detail" ? ["a", "b"] : []
  resource answers = read(id) for id in ids as shape number
  view
    column
      text answers.join(",") height=24
      text `${pending(answers)}/${failed(answers)}` height=24
"#,
    );
    let ok = Answer::Bytes(b"7");
    let fail = Answer::Failure(FailureKind::Timeout);
    let fixed = [
        Open("/detail"),
        Reply(1, ok),
        Open("/"),
        Reply(0, fail),
        Open("/detail"),
        Drain(true, ok),
    ];
    compare(&f, &fixed, strict::Seed::None).unwrap();
    assert!(compare(&f, &fixed, strict::Seed::DropCancellation).is_err());
    for seed in 1..=64 {
        let mut rng = contract_difftest::rng::Rng::new(seed);
        let mut steps = vec![Open("/detail")];
        for _ in 0..24 {
            steps.push(match rng.range(0, 6) {
                0 => Open("/detail"),
                1 => Open("/"),
                2 => Reply(0, fail),
                3 => Drain(false, fail),
                _ => Drain(true, ok),
            });
        }
        compare(&f, &steps, strict::Seed::None)
            .unwrap_or_else(|e| panic!("draw {seed} {steps:?}: {e}"));
    }
}

#[test]
fn distinct_families_release_members_in_runtime_row_order() {
    use Input::{Drain, Press};
    let f = fixture(
        r#"source read(id: string) as shape number
  url "https://items.example/{id}"
component App
  state keys = ["a"]
  state others = ["b"]
  state suffix = ""
  resource first = read(id + suffix) for id in keys as shape number
  resource second = read(id + suffix) for id in others as shape number
  action add
    keys = ["a", "c"]
  action change
    suffix = "x"
  view
    column
      text first.join(",") height=24
      text second.join(",") height=24
      button "Add" press=add testId="add" width=96 height=32
      button "Change" press=change testId="change" width=96 height=32
"#,
    );
    let steps = [
        Press("add"),
        Press("change"),
        Drain(true, Answer::Bytes(b"4")),
    ];
    compare(&f, &steps, strict::Seed::None).unwrap();
}
#[path = "requests/failures.rs"]
mod failures;

#[test]
fn viewport_answers_use_each_destinations_fields_at_open_and_resize() {
    let source = r#"shape Full
  width: number
  height: number
  devicePosture: string
  horizontalViewportSegments: number
  verticalViewportSegments: number

shape Pane
  verticalViewportSegments: number
  width: number

component App
  state active = true
  resource window = exactViewport() as shape Full
  resource pane = exactViewport() when active as shape Pane else empty()
  action flip
    active = not active
  action retry
    refresh pane
  view
    column width=256 height=160
      text `${window.width}/${window.height}/${window.devicePosture}/${window.horizontalViewportSegments}/${window.verticalViewportSegments}` height=24 testId="window"
      text `${pane.width}/${pane.verticalViewportSegments}/${pending(pane)}/${failed(pane)}` height=24 testId="pane"
      button "Gate" press=flip width=96 height=32 testId="flip"
      button "Retry" press=retry width=96 height=32 testId="retry"
"#;
    let f = fixture(source);
    let resize = |width, height| {
        Input::Resize(Viewport {
            width,
            height,
            ..VIEWPORT
        })
    };
    let fixed = [
        resize(340., 590.),
        resize(340.002, 590.),
        Input::Press("flip"),
        resize(620., 300.),
        Input::Press("flip"),
        Input::Press("retry"),
        resize(-1., 300.),
        resize(320., 640.),
    ];
    let mut reference = current(&f.plan);
    step(&mut reference, Input::Open("/"));
    assert_eq!(
        visible(&mut reference, "window").as_deref(),
        Some("320/640/continuous/1/1")
    );
    assert_eq!(
        visible(&mut reference, "pane").as_deref(),
        Some("320/1/false/false")
    );
    step(&mut reference, resize(340., 590.));
    assert_eq!(
        visible(&mut reference, "pane").as_deref(),
        Some("340/1/false/false")
    );
    compare(&f, &fixed, strict::Seed::None).unwrap();
    assert!(compare(&f, &fixed, strict::Seed::WiderViewport).is_err());
    for seed in 1..=64 {
        let mut rng = contract_difftest::rng::Rng::new(seed);
        let mut steps = Vec::new();
        for _ in 0..16 {
            steps.push(match rng.range(0, 6) {
                0 => Input::Press("flip"),
                1 => Input::Press("retry"),
                2 => resize(-1., 400.),
                3 => resize(320., 640.),
                _ => resize(
                    300. + rng.range(0, 300) as f32 + 0.002,
                    400. + rng.range(0, 200) as f32,
                ),
            });
        }
        compare(&f, &steps, strict::Seed::None).unwrap_or_else(|e| panic!("draw {seed}: {e}"));
    }
}

#[test]
fn a_refused_viewport_keeps_its_value_and_the_request_issued_from_it() {
    let source = r#"shape Window
  width: number

source read(n: number) as shape number
  url "https://data.example.test/items/{n}"

component App
  resource window = exactViewport() as shape Window
  resource result = read(window.width) as shape number
  derive valid = range(window.width == 275 ? -1 : 1).length
  view
    column width=256 height=160
      text `${window.width}/${valid}/${result}/${pending(result)}` height=24 testId="sample"
"#;
    let f = plans::Fixture {
        name: "viewport request".into(),
        plan: contract::compile(source).unwrap(),
        kind: plans::Kind::Fetch,
    };
    let resize = |width| Input::Resize(Viewport { width, ..VIEWPORT });
    let steps = [
        resize(340.),
        resize(275.),
        Input::Reply(1, Answer::Bytes(b"7")),
        resize(400.),
        Input::Reply(0, Answer::Bytes(b"3")),
        Input::Reply(2, Answer::Bytes(b"4")),
    ];
    let mut reference = current(&f.plan);
    step(&mut reference, Input::Open("/"));
    let accepted = step(&mut reference, resize(340.));
    assert_eq!(accepted.outcome, Outcome::Resize(Verdict::Accepted));
    let refused = step(&mut reference, resize(275.));
    assert_eq!(refused.outcome, Outcome::Resize(Verdict::AppRefused));
    assert!(refused.releases.is_empty() && refused.cancelled.is_empty());
    assert_eq!(
        visible(&mut reference, "sample").as_deref(),
        Some("340/1/0/true")
    );
    compare(&f, &steps, strict::Seed::None).unwrap();
    assert!(compare(&f, &steps, strict::Seed::DropCancellation).is_err());
}

#[path = "requests/dependencies.rs"]
mod dependencies;
#[path = "requests/generations.rs"]
mod generations;
