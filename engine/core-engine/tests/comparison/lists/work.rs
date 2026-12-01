use super::*;
use exact_plan::Value;

#[test]
fn an_end_action_replaces_membership_through_the_engine_settle_loop() {
    let source = r#"component App
  resource first = initialRows() as shape number[] else empty()
  resource page = nextRows() as shape number[] else empty()
  state values: number[] = []
  derive shown = values.length == 0 ? first : values
  action reached
    values = page
  view
    list appearance="none" virtualized=true estimated-item-height=24 width=120 height=96 reach-margin="0px" testId="list" reachend=reached
      for i in shown key=i
        view height=24 testId=`row-${i}`
"#;
    let plan = contract::compile(source).unwrap();
    for n in [100usize, 10_000, 1_000_000] {
        let mut host = Host::new(
            CoreEngine::new(&plan, 7, grid_baseline_inputs()).unwrap(),
            &plan,
        );
        host.engine.open("/").unwrap();
        let calls = host.engine.take_calls();
        assert_eq!(calls.len(), 2);
        for call in calls {
            let len = match call.source.as_str() {
                "initialRows" => n,
                "nextRows" => n + 1,
                source => panic!("unexpected source {source}"),
            };
            let args = Value::list((0..len).map(|i| Value::Number(i as f64)).collect());
            assert_eq!(
                host.engine
                    .deliver(&call.capability, Reply::Called(Ok(args.to_bytes()))),
                Verdict::Accepted
            );
        }
        host.receive().unwrap();
        assert!(generated::find(&mut host, "row-0").is_some());
        let node = generated::find(&mut host, "list").unwrap();
        let before = host.engine.table_work().unwrap();
        let start = host.engine.next_turn_index();
        let verdicts = host.send(Event::Scroll {
            node,
            motion: ScrollMotion::End,
            position: None,
        });
        host.receive().unwrap();
        assert_eq!(verdicts, (Verdict::Queued, Verdict::Accepted));
        let after = host.engine.table_work().unwrap();
        let turns = host.engine.turns(start);
        let [turn] = turns.as_slice() else {
            panic!("one host scroll")
        };
        let Cause::Event(Event::Scroll {
            position: Some(position),
            ..
        }) = turn.cause
        else {
            panic!("settled scroll")
        };
        let max = ((n + 1) * 24 - 96) as f64;
        assert_eq!(
            position,
            ScrollPosition {
                offset: max,
                maximum: max
            }
        );
        assert_eq!(turn.writes.len(), 1);
        let written = &turn.writes[0];
        assert_eq!(written.slot, "values");
        let page: Vec<usize> = serde_json::from_str(&written.value).unwrap();
        assert!(page.into_iter().eq(0..=n));
        assert!(generated::find(&mut host, &format!("row-{n}")).is_some());
        let keys = after.keys_compared - before.keys_compared;
        let rendered = after.rows_rendered - before.rows_rendered;
        println!("{n} end-page: {keys} keys, {rendered} rows, end {max}");
        if cfg!(debug_assertions) {
            assert!((n as u64..=n as u64 + 256).contains(&keys) && rendered <= 32);
        }
    }
}
