use super::*;

const SCALAR: &str = r#"source read(id: number) as shape number
  url "https://requests.example/{id}"
component App
  state id = 1
  state on = true
  resource result = read(id) when on as shape number else empty()
  derive why = failure(result)
  action retry
    refresh result
  action change
    id = id + 1
  action toggle
    on = not on
  view
    column
      text (match why { case some(f) => `${f.code}=${f.message}/${f.reason}`, case none => "none" }) height=32
      text `${result} ${pending(result)} ${failed(result)}` height=24
      button "Retry" press=retry testId="retry" width=96 height=32
      button "Change" press=change testId="change" width=96 height=32
      button "Toggle" press=toggle testId="toggle" width=96 height=32
"#;

#[test]
fn resource_failure_records_agree_through_replacement_closure_and_retries() {
    use Input::{Drain, Press, Reply};
    let f = fixture(SCALAR);
    let fail = Answer::Failure(FailureKind::Timeout);
    let ok = Answer::Bytes(b"42");
    let fixed = [
        Reply(0, fail),
        Press("toggle"),
        Press("toggle"),
        Reply(1, Answer::Status),
        Press("retry"),
        Press("change"),
        Reply(2, ok),
        Reply(3, Answer::Empty),
        Press("retry"),
        Drain(false, Answer::Mistyped),
        Press("change"),
        Drain(false, ok),
    ];
    compare(&f, &fixed, strict::Seed::None).unwrap();
    assert!(compare(&f, &fixed, strict::Seed::ChangeFailure).is_err());
    let f_call = fixture(
        SCALAR
            .split_once("component App")
            .map(|(_, body)| format!("component App{body}"))
            .unwrap()
            .as_str(),
    );
    for (f, ok, bad) in [
        (&f, ok, fail),
        (
            &f_call,
            Answer::Value(7),
            Answer::CallFailure(CallFailureKind::BadArguments),
        ),
    ] {
        let focused = [
            Drain(false, bad),
            Press("retry"),
            Drain(false, Answer::Mistyped),
            Press("change"),
            Drain(false, ok),
        ];
        compare(f, &focused, strict::Seed::None).unwrap();
        for seed in 1..=64 {
            let mut rng = contract_difftest::rng::Rng::new(seed);
            let mut steps = Vec::new();
            for _ in 0..24 {
                steps.push(match rng.range(0, 9) {
                    0 => Press("toggle"),
                    1 => Press("change"),
                    2 => Press("retry"),
                    3 => Reply(0, bad),
                    4 => Drain(false, bad),
                    5 => Drain(true, Answer::Mistyped),
                    6 => Drain(false, Answer::Empty),
                    _ => Drain(true, ok),
                });
            }
            compare(f, &steps, strict::Seed::None)
                .unwrap_or_else(|e| panic!("draw {seed} {steps:?}: {e}"));
        }
    }
}

#[test]
fn a_family_exposes_the_first_live_failure_in_list_order() {
    use Input::{Drain, Press, Reply};
    let source = r#"source read(id: string) as shape number
  url "https://items.example/{id}"
component App
  state ids = ["a","b"]
  resource rows = read(id) for id in ids as shape number
  action move
    ids = ["b","a","b"]
  action remove
    ids = ["a"]
  action retry
    refresh rows
  view
    column
      text (match failure(rows) { case some(f) => `${f.code}:${f.message}`, case none => "none" }) height=32
      text `${pending(rows)}/${failed(rows)}` height=24
      button "Move" press=move testId="move" width=96 height=32
      button "Remove" press=remove testId="remove" width=96 height=32
      button "Retry" press=retry testId="retry" width=96 height=32
"#;
    let f = fixture(source);
    let fail = Answer::Failure(FailureKind::Timeout);
    let steps = [
        Reply(1, Answer::Status),
        Reply(0, fail),
        Press("move"),
        Press("remove"),
        Press("retry"),
        Drain(false, Answer::Bytes(b"8")),
    ];
    compare(&f, &steps, strict::Seed::None).unwrap();
    assert!(compare(&f, &steps, strict::Seed::ChangeFailure).is_err());
    for seed in 1..=64 {
        let mut rng = contract_difftest::rng::Rng::new(seed);
        let mut steps = Vec::new();
        for _ in 0..24 {
            steps.push(match rng.range(0, 8) {
                0 => Press("move"),
                1 => Press("remove"),
                2 => Press("retry"),
                3 => Reply(0, fail),
                4 => Drain(false, fail),
                5 => Drain(true, Answer::Status),
                _ => Drain(false, Answer::Bytes(b"9")),
            });
        }
        compare(&f, &steps, strict::Seed::None)
            .unwrap_or_else(|e| panic!("draw {seed} {steps:?}: {e}"));
    }
}

#[test]
fn resource_graphql_reasons_and_pointer_diagnostics_survive_projection() {
    use Input::{Press, Reply};
    let f = fixture(&SCALAR.replace(
        r#"url "https://requests.example/{id}""#,
        "url \"https://requests.example/graph\"\n  graphql \"query($id: Int!) { result(id: $id) }\"\n  pointer \"/data/result\"",
    ));
    let steps = [
        Reply(0, Answer::Bytes(br#"{"data":{"result":5},"errors":[{"message":"denied","extensions":{"code":"NO_ACCESS"}}]}"#)),
        Press("retry"), Reply(1, Answer::Bytes(br#"{"data":{}}"#)),
        Press("retry"), Reply(2, Answer::Bytes(br#"{"data":{"result":4}}"#)),
    ];
    compare(&f, &steps, strict::Seed::None).unwrap();
    assert!(compare(&f, &steps, strict::Seed::ExchangeReplies).is_err());
}

#[test]
fn refused_readers_publish_the_failure_on_the_following_turn() {
    use Input::{Press, Reply};
    let source = SCALAR.replace("  action retry", "  state count = 0\n  action observe\n    count = count + 1\n  action retry")
        .replace("      button \"Retry\"", "      button \"Observe\" press=observe testId=\"observe\" width=96 height=32\n      button \"Retry\"");
    for (reader, answer) in [
        ("derive level = result * 3e307", b"7".as_slice()),
        ("derive level = range(result).length", b"-1"),
        (
            "resource level = read(range(result).length) as shape number",
            b"-1",
        ),
        (
            "resource level = read(2) when range(result).length > 0 as shape number",
            b"-1",
        ),
    ] {
        let f = fixture(
            &source
                .replace("  derive why", &format!("  {reader}\n  derive why"))
                .replace(
                    "      text (match why",
                    "      text level.toString() height=24\n      text (match why",
                ),
        );
        let steps = [
            Reply(0, Answer::Bytes(answer)),
            Press("observe"),
            Press("retry"),
            Input::Drain(false, Answer::Bytes(b"2")),
        ];
        compare(&f, &steps, strict::Seed::None).unwrap_or_else(|e| panic!("{reader}: {e}"));
    }
}

fn message_plan(reader: &str, view: &str) -> plans::Fixture {
    fixture(&format!(
        r#"source read() as shape number
  url "https://requests.example/value"
component App
  state count = 0
  resource result = read() as shape number
{reader}  action observe
    count = count + 1
  view
    column
      text (match failure(result) {{ case some(f) => f.message, case none => "none" }}) testId="why" height=24
      button "Observe" press=observe testId="observe" width=96 height=32
{view}
"#
    ))
}

fn failure_after_reply<E: Engine + Deadlines>(mut host: Host<E>, body: &[u8]) -> (Verdict, String) {
    host.engine.open("/").unwrap();
    assert_eq!(host.receive(), Ok(Some(Verdict::Accepted)));
    let work = host.engine.take_work().pop().unwrap();
    let verdict = host
        .engine
        .deliver(&work.capability, response(200, body.to_vec()));
    host.receive().unwrap();
    let event = contract_difftest::script::Event::Tap("observe".into());
    assert_eq!(
        case_input(&mut host, &event),
        Ok((Verdict::Queued, Verdict::Accepted))
    );
    host.receive().unwrap();
    let Ok(Answered::Node(Some(node))) = host.engine.sync(Question::Find {
        test_id: "why".into(),
    }) else {
        panic!("missing failure reader")
    };
    let Ok(Answered::Texts(text)) = host.engine.sync(Question::Text { node }) else {
        panic!("missing failure text")
    };
    (verdict, text.concat())
}

#[test]
fn refusal_messages_at_row_string_and_layout_boundaries() {
    let long = format!("  state word = \"{}\"\n  derive length = (result > 0 ? word.replaceAll(\"x\", word) : \"\").length\n", "x".repeat(8193));
    let row =
        "      for x in [1] key=(result > 0 ? x / 0 : x)\n        text x.toString() height=24";
    let grid = "      view display=\"grid\" width=101\n        for x in range(result) key=x\n          view height=1";
    let string = message_plan(&long, "      text length.toString() height=24");
    let bound =
        "Trap(StringTooLong { pc: 35 }) in derive \"length\": past the 64 MiB a string may hold";
    let key = "Instance(KeyKind { region: RegionsId(0) })";
    for (plan, message) in [(message_plan("", row), key), (string, bound)] {
        let (core, current) = hosts(&plan.plan, false).unwrap();
        let observed = failure_after_reply(current, b"1");
        assert_eq!(observed, (Verdict::CommitRefused, message.to_owned()));
        assert_eq!(failure_after_reply(core, b"1"), observed);
    }
    let f = message_plan("", grid);
    let (a, b) = hosts(&f.plan, false).unwrap();
    assert_eq!(
        failure_after_reply(b, b"4097"),
        (Verdict::Accepted, "none".into())
    );
    assert_eq!(
        failure_after_reply(a, b"4097"),
        (
            Verdict::CommitRefused,
            "layout.grid-track-limit: limit the grid to 4,096 tracks per axis".into()
        )
    );
}
