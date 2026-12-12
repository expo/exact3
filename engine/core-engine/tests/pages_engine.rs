#[path = "support/pages.rs"]
mod pages;

use exact_engine_api::{Engine, Reply, Verdict};
use pages::{boot, journey, offline, present, press};

#[test]
fn only_demand_advances_the_live_chain() {
    journey();
}

#[test]
fn a_signed_zero_input_can_change_the_request() {
    let mut engine = boot(pages::SIGNED_ZERO);
    let first = engine.take_work().pop().unwrap();
    assert!(first.url.ends_with("/pos/first"));
    present(&mut engine);
    press(&mut engine, "flip");
    assert_eq!(engine.take_cancelled(), [first.capability.ticket()]);
    let next = engine.take_work().pop().unwrap();
    assert!(next.url.ends_with("/neg/first"));
}

#[test]
fn an_account_enabled_host_links_page_requests() {
    let plan = contract::compile(pages::APP).unwrap();
    let mut engine =
        exact_core_engine::CoreEngine::new_with_accounts(plan, 1, pages::host()).unwrap();
    engine.open("/").unwrap();
    assert_eq!(engine.take_work().len(), 1);
}

#[test]
fn retry_on_a_single_answer_only_repeats_a_failed_request() {
    let mut engine = boot(
        r#"
source one() -> number:
  url "https://requests.example/one"
component App:
  resource single = one()
  action again:
    retry single
  view:
    column:
      text `${pending(single)} ${failed(single)} ${single}`
      button "Retry" press=again testId="again"
"#,
    );
    assert!(present(&mut engine));
    let work = engine.take_work();
    assert_eq!(work.len(), 1);
    press(&mut engine, "again");
    assert!(!present(&mut engine));
    assert!(engine.take_work().is_empty());
    assert_eq!(
        engine.deliver(&work[0].capability, offline()),
        Verdict::Accepted
    );
    assert!(present(&mut engine));
    press(&mut engine, "again");
    assert!(present(&mut engine));
    let retry = engine.take_work();
    assert_eq!(retry.len(), 1);
    assert!(retry[0].forced);
    assert_ne!(work[0].capability.ticket(), retry[0].capability.ticket());
    let ok = Reply::Response {
        status: 200,
        headers: vec![],
        body: b"1".to_vec(),
    };
    assert_eq!(engine.deliver(&retry[0].capability, ok), Verdict::Accepted);
    assert!(present(&mut engine));
    press(&mut engine, "again");
    assert!(!present(&mut engine));
    assert!(engine.take_work().is_empty());
}

#[test]
fn an_app_page_is_never_journaled_as_a_replacement_for_the_chain() {
    use exact_engine_api::Calls;
    use exact_plan::Value;

    let mut engine = boot(
        r#"
type Page = { token: string? }
component App:
  resource feed = fetch(cursor) pages cursor: string next p => p.token limit 3 as shape Page
  action advance:
    more feed
  view:
    column:
      text `${feed.length} ${failedMore(feed)}`
      button "More" press=advance testId="more"
"#,
    );
    assert!(present(&mut engine));
    for attempt in 0..2 {
        if attempt != 0 {
            press(&mut engine, "more");
        }
        let [call] = engine.take_calls().try_into().ok().expect("one call");
        let page = Value::record(vec![Value::some(Value::str("same"))]);
        assert_eq!(
            engine.deliver(&call.capability, Reply::Called(Ok(page.to_bytes()))),
            Verdict::Accepted
        );
        assert!(present(&mut engine));
    }
    assert!(engine
        .turns(0)
        .iter()
        .flat_map(|turn| &turn.writes)
        .all(|write| write.slot != "feed"));
}
