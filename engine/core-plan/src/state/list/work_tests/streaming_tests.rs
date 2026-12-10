use super::*;

#[test]
fn streaming_chat_list_10k_rows_measures_one_dirty_row_with_zero_whole_invalidations() {
    const CHAT_DOC: &str = r#"type Msg = {
  id: number,
  body: string,
  has_widget: bool,
}
component App:
  state messages: Msg[] = []
  state stream_tail = ""
  action set_messages(m: Msg[]):
    messages = m
  action append_token(tok: string):
    stream_tail = tok
  view:
    list listStyle="none" virtualized=true scrollFollowEnd=true estimated-item-height=24 height=96 width=160 testId="chat":
      for m in messages key=m.id:
        view testId=`msg-${m.id}`:
          if m.has_widget:
            text stream_tail height=24
          else:
            text m.body height=24
"#;
    let p = Plan::decode(&contract::compile(CHAT_DOC).unwrap().encode()).unwrap();
    let mut s = crate::boot(&p, 1, Constraints::new(160 * 64, 96 * 64)).unwrap();
    let id = s.target("chat").unwrap();

    let msg = |i: i32, body: &str, has_widget: bool| {
        Value::record(vec![
            Value::Number(f64::from(i)),
            Value::str(body),
            Value::Bool(has_widget),
        ])
    };
    let n = 10_000i32;
    let mut rows: Vec<Value> = (0..n)
        .map(|i| msg(i, "earlier message", i == n - 1))
        .collect();
    s.action(ActionsId(0), &[Value::list(rows.clone())])
        .unwrap();
    let end = s.window_position(id).unwrap().1;
    settle(&mut s, id, end);

    let base_whole = s.list(id).unwrap().whole_invalidations;
    // Stream 10 tokens into the tail row via `stream_tail`: only 1 mounted row reads
    // `stream_tail`, so 0 whole-index invalidations happen and only 1 dirty row renders.
    for step in 1..=10 {
        let render_before = s.core().table_work().read().rows_rendered;
        s.action(ActionsId(1), &[Value::str(&format!("token {step}"))])
            .unwrap();
        let rendered = s.core().table_work().read().rows_rendered - render_before;
        if cfg!(debug_assertions) {
            assert_eq!(
                rendered, 1,
                "streaming token {step} rendered {rendered} rows"
            );
        }
        assert_eq!(
            s.list(id).unwrap().whole_invalidations,
            base_whole,
            "streaming token {step} must not invalidate the entire 10k SizeIndex"
        );
        let at = s.window_position(id).unwrap().0;
        let _ = s.report_window(id, at).unwrap();
        assert_eq!(s.list(id).unwrap().whole_invalidations, base_whole);
    }

    // Appending a new chat message also preserves all 10,000 surviving measured heights
    // with 0 whole-index invalidations and follows the end automatically.
    let before_max = s.window_position(id).unwrap().1;
    rows.push(msg(n, "brand new reply", false));
    s.action(ActionsId(0), &[Value::list(rows)]).unwrap();
    assert_eq!(
        s.list(id).unwrap().whole_invalidations,
        base_whole,
        "appending a chat row must not trigger whole-index invalidation"
    );
    let (after_offset, after_max) = s.window_position(id).unwrap();
    assert!(after_max > before_max, "extent grew on append");
    assert!(
        (after_offset - after_max).abs() <= 1.0,
        "scrollFollowEnd keeps offset ({after_offset}) pinned to end ({after_max})"
    );
}
