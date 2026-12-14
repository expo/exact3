//! LLP 1262. The carrier holds every HTTP capability, including cancelled
//! ones, so a schedule can deliver replies in any order without a clock.

use exact_core_engine::{Capability, CoreEngine, HostInputs};
use exact_engine_api::{
    Acknowledgement, Answered, Deadlines, Engine, Event, FailureKind, Measurement, Metrics,
    Question, Reply, StyledPlatform, Verdict, DEFAULT_VIEWPORT,
};
use exact_plan::Plan;
use serde_json::{json, Value};

pub const APP: &str = r#"
type Criteria = { term: string }
type Filter = { query: string, after: string? }
type Page = { items: string[4], token: string? }
source catalog(filter: Filter) -> Page:
  url "https://requests.example/catalog"
  method "POST"
  body json

component App:
  state query = Criteria(term="a")
  state enabled = true
  state follow = true
  state window = 1
  resource feed = catalog(Filter(query=query.term, after=cursor))
    pages cursor: string
    next page => follow ? page.token : none
    limit 3
    when enabled && window > 0
  derive items = feed.map(p => p.items).flat()
  derive ready = current(feed) ? "current" : "stale"
  derive head = pending(feed) ? "loading" : (failed(feed) ? "failed" : "idle")
  derive tail = pendingMore(feed) ? "loading" : (failedMore(feed) ? "failed" : (capped(feed) ? "capped" : "idle"))
  derive headError = match failure(feed) { case some(f) => "/" + f.message, case none => "" }
  derive tailError = match failureMore(feed) { case some(f) => "/" + f.message, case none => "" }
  action advance:
    more feed
  action again:
    retry feed
  action advanceOrRetry:
    more feed
    retry feed
  action reload:
    refresh feed
  action search:
    query = Criteria(term="b")
  action toggle:
    enabled = !enabled
  action stop:
    follow = false
  action widen:
    window = window + 1
  view:
    column:
      text `${feed.length}[${items.join(",")}] ${ready} ${head}${headError} ${hasMore(feed)} ${tail}${tailError}` testId="state"
      button "More" press=advance testId="more"
      button "Retry" press=again testId="retry"
      button "Continue" press=advanceOrRetry testId="both"
      button "Refresh" press=reload testId="refresh"
      button "Search" press=search testId="search"
      button "Toggle" press=toggle testId="toggle"
      button "Stop" press=stop testId="stop"
      button "Widen" press=widen testId="widen"
"#;

pub const SIGNED_ZERO: &str = r#"
source load(side: string, after: string) -> string:
  url "https://requests.example/{side}/{after}"
component App:
  state x = 0
  resource feed = load(1 / x < 0 ? "neg" : "pos", cursor ?? "first")
    pages cursor: string
    next page => some(page)
    limit 3
  action flip:
    x = x * -1
  view:
    column:
      text feed.length.toString() testId="state"
      button "Flip" press=flip testId="flip"
"#;

struct FixedMeasure;
impl StyledPlatform for FixedMeasure {
    fn measure(&self, _: &Measurement<'_>) -> Metrics {
        Metrics::new(80., 20., 15.)
    }
}

pub(super) fn host() -> HostInputs {
    HostInputs {
        viewport: DEFAULT_VIEWPORT,
        platform: Box::new(FixedMeasure),
        column: exact_kernel_style::style::metrics::Column::Web,
    }
}

pub(super) fn boot(source: &str) -> CoreEngine {
    let plan = contract::compile(source).expect("compile");
    let plan = Plan::decode(&plan.encode()).expect("round trip");
    let mut engine = CoreEngine::new(plan, 1, host()).unwrap();
    engine.open("/").unwrap();
    engine
}

fn find(engine: &mut CoreEngine, id: &str) -> u32 {
    let found = engine.sync(Question::Find { test_id: id.into() }).unwrap();
    let Answered::Node(Some(node)) = found else {
        panic!("missing {id}")
    };
    node
}

pub(super) fn press(engine: &mut CoreEngine, id: &str) {
    let node = find(engine, id);
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted, "{id}");
}

pub(super) fn present(engine: &mut CoreEngine) -> bool {
    let Some(revision) = engine.take_revision().unwrap() else {
        return false;
    };
    let h = revision.header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
    true
}

pub(super) fn offline() -> Reply {
    Reply::Failed {
        kind: FailureKind::Network,
        message: "offline".into(),
    }
}

#[derive(Debug, Clone, Copy)]
enum Step {
    Boot,
    Press(&'static str),
    Page(usize, &'static [&'static str], Option<&'static str>),
    Fail(usize),
}

const LOADING: &str = "0[] stale loading false idle";
const EMPTY: &str = "0[] stale idle false idle";
const FIRST: &str = "1[A] current idle true idle";
const FETCHING: &str = "1[A] current idle true loading";
const OFFLINE: &str = "1[A] current idle true failed/offline";
const CAPPED: &str = "3[A,B,C] current idle false capped";
const STUCK: &str = "1[A] current idle true failed/non-advancing pagination cursor";
const REFRESHING: &str = "2[A,D] current loading true idle";
const REFRESH_FAILED: &str = "2[A,D] current failed/offline true idle";
const EXHAUSTED: &str = "1[E] current idle false idle";

/// Each step fixes the visible state, the only request allowed and the
/// zero-based request to cancel. Keep the captured trace for the Web host.
pub fn journey() -> Value {
    use Step::*;
    // Request expectations include the cache bypass flag. Reopening a
    // closed gate bypasses cached replies like an explicit refresh.
    let head = Some(("a", None, false));
    let reload = Some(("a", None, true));
    // An empty string is a continuation token. Only `none` means exhausted.
    let next = Some(("a", Some(""), false));
    let retry = Some(("a", Some(""), true));
    let third = Some(("a", Some("y"), false));
    let changed = Some(("b", None, false));
    let reopened = Some(("b", None, true));
    let schedule = [
        (Boot, LOADING, head, None),
        (Press("more"), LOADING, None, None),
        (Press("retry"), LOADING, None, None),
        (Page(0, &["A"], Some("")), FIRST, None, None),
        (Press("retry"), FIRST, None, None),
        (Press("more"), FETCHING, next, None),
        (Press("more"), FETCHING, None, None),
        (Fail(1), OFFLINE, None, None),
        (Press("more"), OFFLINE, None, None),
        (Press("retry"), FETCHING, retry, None),
        (Press("retry"), FETCHING, None, None),
        (
            Page(2, &["B", "C"], Some("y")),
            "2[A,B,C] current idle true idle",
            None,
            None,
        ),
        (
            Press("more"),
            "2[A,B,C] current idle true loading",
            third,
            None,
        ),
        (Page(3, &[], Some("z")), CAPPED, None, None),
        (Press("more"), CAPPED, None, None),
        (Press("retry"), CAPPED, None, None),
        // A repeated cursor cannot publish even a valid page. Retry sends
        // the same token and the next successful page fills the same slot.
        (
            Press("refresh"),
            "3[A,B,C] current loading false capped",
            reload,
            None,
        ),
        (Page(4, &["A"], Some("")), FIRST, None, None),
        // Of the two statements, only more can act on a healthy tail,
        // neither can act while pending, and only retry can bypass a failure.
        (Press("both"), FETCHING, next, None),
        (Press("both"), FETCHING, None, None),
        (Page(5, &["bad"], Some("")), STUCK, None, None),
        (Press("more"), STUCK, None, None),
        (Press("both"), FETCHING, retry, None),
        (
            Page(6, &["D"], Some("y")),
            "2[A,D] current idle true idle",
            None,
            None,
        ),
        // A refresh supersedes a pending tail. The old two pages stay
        // current until the replacement head lands, even across a failure.
        (
            Press("more"),
            "2[A,D] current idle true loading",
            third,
            None,
        ),
        (Press("refresh"), REFRESHING, reload, Some(7usize)),
        (Press("more"), REFRESHING, None, None),
        (Fail(8), REFRESH_FAILED, None, None),
        (Press("more"), REFRESH_FAILED, None, None),
        (Press("retry"), REFRESHING, reload, None),
        (Page(7, &["late"], None), REFRESHING, None, None),
        (Page(9, &["E"], None), EXHAUSTED, None, None),
        (Press("more"), EXHAUSTED, None, None),
        (Press("retry"), EXHAUSTED, None, None),
        // The query is nested alongside the cursor. Closing the gate also
        // aborts the replacement head. Both retired replies arrive late.
        (
            Press("refresh"),
            "1[E] current loading false idle",
            reload,
            None,
        ),
        (Page(10, &["A"], Some("")), FIRST, None, None),
        (Press("more"), FETCHING, next, None),
        (Press("search"), LOADING, changed, Some(11)),
        (Press("search"), LOADING, None, None),
        (Press("toggle"), EMPTY, None, Some(12)),
        (Press("more"), EMPTY, None, None),
        (Press("toggle"), LOADING, reopened, None),
        (Fail(11), LOADING, None, None),
        (Page(13, &["A"], Some("")), FIRST, None, None),
        (Page(12, &["late"], None), FIRST, None, None),
        // The gate still holds and the request bytes stay identical.
        // A capture of either the gate or the continuation starts a new chain.
        (Press("widen"), LOADING, changed, None),
        (Page(14, &["A"], Some("")), FIRST, None, None),
        (Press("stop"), LOADING, changed, None),
        (Page(15, &["E"], Some("y")), EXHAUSTED, None, None),
        (Press("more"), EXHAUSTED, None, None),
    ];

    let mut engine = boot(APP);
    let mut caps = Vec::<Capability>::new();
    let mut requests = Vec::new();
    let mut cancelled = Vec::<usize>::new();
    let mut releases = Vec::new();
    let mut aborts = Vec::new();
    let mut frames = Vec::new();
    let mut steps = Vec::new();
    let mut previous = "";
    for (step, expected, request, cancel) in schedule {
        match step {
            Boot => {}
            Press(id) => {
                press(&mut engine, id);
                steps.push(json!({"press":id}));
            }
            Page(i, ..) | Fail(i) => {
                let reply = if let Page(_, items, token) = step {
                    let body = json!({"items":items,"token":token});
                    steps.push(json!({"deliver":i,"body":body}));
                    Reply::Response {
                        status: 200,
                        headers: vec![],
                        body: serde_json::to_vec(&body).unwrap(),
                    }
                } else {
                    steps.push(json!({"deliver":i,"error":"offline"}));
                    offline()
                };
                let verdict = if cancelled.contains(&i) {
                    Verdict::Cancelled
                } else {
                    Verdict::Accepted
                };
                assert_eq!(engine.deliver(&caps[i], reply), verdict, "{step:?}");
            }
        }
        let work = engine.take_work();
        assert_eq!(work.len(), usize::from(request.is_some()), "{step:?}");
        if let Some((query, after, forced)) = request {
            assert_eq!(work[0].forced, forced, "{step:?}");
            let body: Value = serde_json::from_slice(&work[0].body).unwrap();
            assert_eq!(
                body,
                json!({"filter":{"query":query,"after":after}}),
                "{step:?}"
            );
            requests.push(body);
            releases.push(steps.len());
            caps.push(work[0].capability.clone());
        }
        let aborted: Vec<_> = cancel.iter().map(|&i| caps[i].ticket()).collect();
        assert_eq!(engine.take_cancelled(), aborted, "{step:?}");
        if let Some(id) = cancel {
            cancelled.push(id);
            aborts.push([steps.len(), id]);
        }
        assert_eq!(present(&mut engine), previous != expected, "{step:?}");
        assert!(engine.deadline().is_none(), "{step:?}");
        let node = find(&mut engine, "state");
        let Answered::Texts(text) = engine.sync(Question::Text { node }).unwrap() else {
            panic!("missing text")
        };
        let state = text.join("");
        assert_eq!(state, expected, "{step:?}");
        frames.push(json!({"state":state}));
        previous = expected;
    }
    json!({
        "steps": steps,
        "frames": frames,
        "requests": requests,
        "releases": releases,
        "aborts": aborts,
    })
}
