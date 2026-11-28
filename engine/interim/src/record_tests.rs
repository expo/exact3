use super::*;

struct Fixed;
impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: size,
            height: size,
            baseline: size,
        }
    }
}

fn journal() -> Calling<Declared> {
    let plan = contract::compile(
        r#"
shape Answer
  enabled: bool
source read() as shape Answer
  url "https://fixture.example/answer"
component App
  resource answer = read() as shape Answer else empty()
  state n = 0
  action add
    n = n + 1
  view
    column
      button testId="add" press=add
        text `${n}`
      text `${answer.enabled}`
"#,
    )
    .unwrap();
    let mut engine = Calling::new(
        &plan.encode(),
        1,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    engine.map = Some(build::development_map(|_, _| None));
    engine
}

fn check_forgetting(renumber: bool) {
    let mut engine = journal();
    engine.forget_turns(u64::MAX);
    engine.open("/").unwrap();
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: "add".into(),
    }) else {
        panic!("expected an add button");
    };
    let press = |engine: &mut Calling<Declared>| {
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
    };
    press(&mut engine);
    press(&mut engine);
    let expected = engine.turns(0);
    engine.forget_turns(1);
    assert_eq!(Engine::next_turn_index(&engine), 3);
    assert_eq!(engine.turns(0), expected[1..]);
    assert_eq!(engine.turns(1), expected[1..]);
    assert!(engine.turns(u64::MAX).is_empty());
    assert_eq!(
        engine
            .call_turn_heads(0)
            .map(|t| t.index)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert!(engine.detail(0).is_none());
    assert_eq!(engine.detail(1).unwrap().old, [Some("0".into())]);
    engine.forget_turns(0);
    assert_eq!(engine.turns(0), expected[1..]);
    engine.forget_turns(u64::MAX);
    assert_eq!(engine.latest_turn_index(), Some(2));
    assert_eq!(engine.turns(0), expected[2..]);
    assert!(engine.detail(1).is_none());

    press(&mut engine);
    if renumber {
        let kept = engine.turns.len() as u64;
        engine.last_record_mut().unwrap().index = kept - 1;
    }
    assert_eq!(engine.turns(2)[1].index, 3, "next index after forgetting");
    assert_eq!(engine.detail(3).unwrap().old, [Some("2".into())]);
    let work = engine.take_work().pop().unwrap();
    let ticket = Calling::<Declared>::info(&work.capability).ticket;
    let reply = Reply::Response {
        status: 200,
        headers: vec![],
        body: br#"{"enabled":true}"#.to_vec(),
    };
    assert_eq!(
        engine.deliver(&work.capability, reply.clone()),
        Verdict::Accepted
    );
    assert_eq!(engine.turns(4)[0].cause, Cause::Deliver(ticket));
    engine.forget_turns(4);
    assert_eq!(engine.deliver(&work.capability, reply), Verdict::Consumed);
    assert_eq!(engine.turns(5)[0].verdict, Verdict::Consumed);
    assert!(engine.detail(5).is_some());

    let mut engine = Lifecycle::select(engine);
    engine.forget_turns(5);
    assert_eq!(Engine::next_turn_index(&engine), 6);
    assert_eq!(engine.turns(0)[0].index, 5);
    let header = engine.take_revision().unwrap().unwrap().header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            header.session,
            header.revision,
            header.generation
        )),
        Verdict::Accepted,
    );
    assert_eq!(
        engine.post_session_activity(SessionActivity::Suspended),
        Verdict::Accepted
    );
    assert_eq!(engine.session_records()[0].after_turns, 6);
    assert_eq!(
        engine.post_session_activity(SessionActivity::Running),
        Verdict::Accepted
    );
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.turns(6)[0].index, 6);
}

#[test]
fn forgetting_keeps_the_latest_absolute_index_and_the_live_cursor() {
    check_forgetting(false);
}

#[test]
#[should_panic(expected = "next index after forgetting")]
fn seeded_renumbering_fails_the_absolute_index_check() {
    check_forgetting(true);
}
