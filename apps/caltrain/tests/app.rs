//! The v1 app end to end: `app.contract` → plan → bake → runner → DOM.
//! Authored behavior checked without a platform host.

use exact_engine_api::host_seams::web_runtime::{WebDom, WebError, WebEvent, WebRunner};
use exact_engine_api::host_seams::{
    Answer, DataError, DataSource, Outcome, Request, Response, Store, Target,
};
use exact_plan::{Plan, Value};
use exact_scene_schema::PropId;

/// Test host wrapping a [`DataSource`] to supply the `exactActivities` source
/// and `startActivity`/`updateActivity`/`endActivity` native mutations.
struct CaltrainHost<D> {
    inner: D,
    linked: bool,
    activities: Vec<Value>,
}

impl<D> CaltrainHost<D> {
    fn new(inner: D) -> Self {
        Self {
            inner,
            linked: false,
            activities: Vec::new(),
        }
    }

    fn set_activities_json(&mut self, json: &str) {
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        self.activities = v["activities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| {
                let token = match a["token"].as_str() {
                    Some(s) => Value::some(Value::str(s)),
                    None => Value::Option(None),
                };
                Value::record(vec![
                    Value::str(a["id"].as_str().unwrap()),
                    Value::str(a["kind"].as_str().unwrap()),
                    Value::str(a["state"].as_str().unwrap()),
                    Value::str(a["activityState"].as_str().unwrap()),
                    token,
                ])
            })
            .collect();
    }
}

fn value_to_json(v: &Value) -> serde_json::Value {
    match v {
        Value::Unit => serde_json::Value::Null,
        Value::Bool(b) => serde_json::Value::Bool(*b),
        Value::Number(n) => serde_json::json!(n),
        Value::Option(None) => serde_json::Value::Null,
        Value::Option(Some(inner)) => value_to_json(inner),
        Value::List(items) => serde_json::Value::Array(items.iter().map(value_to_json).collect()),
        Value::Record(fields) => {
            serde_json::Value::Array(fields.iter().map(value_to_json).collect())
        }
        v if v.is_str() => serde_json::Value::String(v.as_str().unwrap_or_default().to_owned()),
        _ => serde_json::Value::Null,
    }
}

impl<D: DataSource> DataSource for CaltrainHost<D> {
    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        if source == "exactActivities" {
            return Ok(Value::record(vec![
                Value::Bool(self.linked),
                Value::list(self.activities.clone()),
                Value::Bool(false),
            ]));
        }
        self.inner.query(source, args)
    }

    fn answer_for(
        &mut self,
        target: Target,
        store: &mut Store,
        source: &str,
        args: &[Value],
    ) -> Result<Answer, DataError> {
        if source == "exactActivities" {
            return self.query(source, args).map(Answer::Now);
        }
        if matches!(source, "startActivity" | "updateActivity" | "endActivity") {
            let body = serde_json::json!({
                "source": source,
                "args": args.iter().map(value_to_json).collect::<Vec<_>>(),
            })
            .to_string()
            .into_bytes();
            return Ok(Answer::Later(Request::native(body)));
        }
        self.inner.answer_for(target, store, source, args)
    }

    fn parse_for(
        &mut self,
        _target: Target,
        _store: &mut Store,
        source: &str,
        _args: &[Value],
        outcome: Outcome,
    ) -> Result<Answer, DataError> {
        if matches!(source, "startActivity" | "updateActivity" | "endActivity") {
            if let Outcome::Response(Response { body, .. }) = outcome {
                let v: serde_json::Value = serde_json::from_slice(&body)
                    .map_err(|e| DataError::Unavailable(e.to_string()))?;
                let id = v["id"].as_str().unwrap_or_default();
                return Ok(Answer::Now(Value::record(vec![Value::str(id)])));
            }
        }
        Err(DataError::UnknownSource(source.into()))
    }
}

fn boot(
    plan: Plan,
    dom: WebDom,
) -> Result<WebRunner<CaltrainHost<caltrain_data::Caltrain>>, WebError> {
    WebRunner::boot(
        plan,
        CaltrainHost::new(caltrain_data::Caltrain),
        dom,
        Default::default(),
        "/",
    )
}

fn live_count(dom: &WebDom) -> usize {
    let mut count = 0;
    let mut stack = dom.roots();
    while let Some(id) = stack.pop() {
        if let Some(n) = dom.node(id) {
            count += 1;
            stack.extend(n.children());
        }
    }
    count
}

fn text_of<D: DataSource>(r: &WebRunner<D>, test_id: &str) -> Option<String> {
    let k = r.kernel();
    let key = k.find_by_test_id(test_id).into_iter().next()?;
    k.node_by_key(key)?
        .props
        .str(PropId::Text)
        .map(str::to_string)
}

fn view_of<D: DataSource>(r: &WebRunner<D>, test_id: &str) -> u32 {
    let k = r.kernel();
    let key = k.find_by_test_id(test_id)[0];
    k.node_by_key(key).unwrap().id
}

fn ids_with_prefix<D: DataSource>(r: &WebRunner<D>, prefix: &str) -> Vec<String> {
    let k = r.kernel();
    let mut out = Vec::new();
    for root in k.roots() {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let n = k.node(id).unwrap();
            if let Some(t) = n.props.str(PropId::TestId) {
                if t.starts_with(prefix) && t != "station-name" && t != "station-search" {
                    out.push(t.to_string());
                }
            }
            let mut c = n.children();
            c.reverse();
            stack.extend(c);
        }
    }
    out
}

#[test]
fn the_app_compiles_deterministically_and_bakes_its_first_frame() {
    let a = caltrain::compile().unwrap();
    let b = caltrain::compile().unwrap();
    assert_eq!(a.encode(), b.encode(), "compiling twice is byte-identical");
    assert_eq!(a.kernel_schema_digest, exact_scene_schema::SCHEMA_DIGEST);
    assert_eq!(a.slots.len(), 22);
    assert_eq!(a.resources.len(), 11);
    assert_eq!(a.actions.len(), 25);
    assert_eq!(a.timers.len(), 1);
    assert!(
        a.resources.iter().all(|r| r.initial.len == 0),
        "unbaked: no compiled data yet"
    );

    let baked = caltrain::build().unwrap();
    assert!(
        baked.resources.iter().all(|r| r.initial.len > 0),
        "baked: every resource has its boot value"
    );
    let bytes = baked.encode();
    let decoded = Plan::decode(&bytes).unwrap();
    assert_eq!(decoded, baked);
    assert_eq!(
        caltrain::build().unwrap().encode(),
        bytes,
        "baking twice is byte-identical"
    );
}

#[test]
fn the_first_frame_needs_no_data_source() {
    /// A source that refuses everything: the baked plan must not ask.
    struct Refusing;
    impl DataSource for Refusing {
        fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
            Err(DataError::Unavailable(format!("boot asked for {source}")))
        }
    }
    let baked = caltrain::build().unwrap();
    let r = WebRunner::boot(
        baked,
        CaltrainHost::new(Refusing),
        WebDom::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    assert_eq!(
        text_of(&r, "station-name").as_deref(),
        Some("Mountain View")
    );
    assert!(live_count(r.kernel()) > 20);
}

#[test]
fn screen_urls_boot_the_picker_and_the_deck() {
    let plan = caltrain::build().unwrap();
    for (url, target) in [
        ("/stations", "stations-screen"),
        ("/web-deck", "deck-screen"),
    ] {
        let mut r = WebRunner::boot(
            plan.clone(),
            CaltrainHost::new(caltrain_data::Caltrain),
            WebDom::with_monospace(),
            Default::default(),
            url,
        )
        .unwrap();
        assert_eq!(r.take_router_change().unwrap().url, url);
        assert_eq!(r.kernel().find_by_test_id(target).len(), 1);
    }
}

#[test]
fn the_home_screen_shows_both_boards_with_live_countdowns() {
    let mut r = boot(caltrain::build().unwrap(), WebDom::with_monospace()).unwrap();
    assert_eq!(
        text_of(&r, "station-name").as_deref(),
        Some("Mountain View")
    );
    assert!(text_of(&r, "home-screen").is_none());
    let north = ids_with_prefix(&r, "dep-mv-north");
    let south = ids_with_prefix(&r, "dep-mv-south");
    assert!(
        north.len() > 3 && south.len() > 3,
        "upcoming trains in both directions: {} / {}",
        north.len(),
        south.len()
    );
    // The first northbound departure after 11:10 UTC on the seeded schedule.
    let first = ids_with_prefix(&r, "countdown-mv-north");
    let countdown = text_of(&r, &first[0]).unwrap();
    let minutes: f64 = countdown.parse().unwrap();
    assert!(minutes > 0.0 && minutes < 60.0, "{countdown}");
    assert!(!r.kernel().find_by_test_id("station-name").is_empty());

    // A minute of ticks under the seekable clock: the countdown drops by one.
    let adv = r.advance(60_000.0);
    assert!(adv.error.is_none(), "{:?}", adv.error);
    let later: f64 = text_of(&r, &first[0]).unwrap().parse().unwrap();
    assert_eq!(later, minutes - 1.0);
}

#[test]
fn an_hour_away_on_the_live_clock_shows_the_time_after_one_tick() {
    let mut r = boot(caltrain::build().unwrap(), WebDom::with_monospace()).unwrap();
    let epoch = r.slot("seededEpoch").and_then(Value::as_number).unwrap();
    // A device's clock: the app was suspended for an hour.
    r.set_live_clock(Some(Box::new(|| 3_600_000.0)));
    r.act("tick", &[]).unwrap();
    assert_eq!(
        r.slot("nowMs").and_then(Value::as_number),
        Some(epoch + 3_600_000.0)
    );
}

#[test]
fn the_home_screen_explains_when_service_has_ended() {
    let now = caltrain_data::DAY_START_MS + 24.0 * 60.0 * 60_000.0;
    let plan = contract::compile_path_source(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("app.contract"),
        &caltrain::SOURCE.replace(
            "state seededEpoch = 1787915400000",
            &format!("state seededEpoch = {now}"),
        ),
    )
    .unwrap();
    let r = boot(plan, WebDom::with_monospace()).unwrap();
    let messages = r.kernel().find_by_test_id("board-north");
    assert_eq!(messages.len(), 1, "the north board stays present");
    assert!(r.kernel().roots().iter().any(|_| {
        let mut found = false;
        for root in r.kernel().roots() {
            let mut stack = vec![root];
            while let Some(id) = stack.pop() {
                let node = r.kernel().node(id).unwrap();
                found |= node.props.str(PropId::Text) == Some("No more trains today");
                stack.extend(node.children());
            }
        }
        found
    }));
}

#[test]
fn changing_station_re_requests_the_boards_and_search_filters_by_key() {
    let mut r = boot(caltrain::build().unwrap(), WebDom::with_monospace()).unwrap();
    r.dispatch(view_of(&r, "change-station"), WebEvent::Press)
        .unwrap();
    assert_eq!(r.take_router_change().unwrap().url, "/stations");
    let nearest = ids_with_prefix(&r, "station-");
    assert_eq!(
        &nearest[..3],
        ["station-mv", "station-sunnyvale", "station-paloalto"],
        "nearest three to Mountain View, then all"
    );
    assert_eq!(nearest.len(), 3 + caltrain_data::STATIONS.len());

    r.dispatch(view_of(&r, "station-search"), WebEvent::Input("san".into()))
        .unwrap();
    let matches = ids_with_prefix(&r, "station-");
    assert_eq!(matches, ["station-sf", "station-sanmateo", "station-sj"]);

    r.dispatch(view_of(&r, "station-sf"), WebEvent::Press)
        .unwrap();
    assert_eq!(r.slot("stationId"), Some(&Value::some(Value::str("sf"))));
    assert_eq!(r.take_router_change().unwrap().url, "/");
    assert_eq!(r.slot("query"), Some(&Value::str("")));
    assert_eq!(
        text_of(&r, "station-name").as_deref(),
        Some("San Francisco")
    );
    assert!(
        ids_with_prefix(&r, "dep-sf-north").is_empty(),
        "nothing goes north of San Francisco"
    );
    assert!(ids_with_prefix(&r, "dep-sf-south").len() > 3);
    assert_eq!(text_of(&r, "board-north"), None);

    // Theme is a command out the side, not app state.
    r.dispatch(view_of(&r, "scheme-dark"), WebEvent::Press)
        .unwrap();
    let commands = r.take_commands();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "setScheme");
    assert_eq!(commands[0].args, vec![Value::str("dark")]);
}

/// A data source that counts what it is asked.
struct Counting {
    inner: caltrain_data::Caltrain,
    queries: usize,
}

impl DataSource for Counting {
    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        self.queries += 1;
        self.inner.query(source, args)
    }
}

#[test]
fn a_reload_keeps_its_place_and_re_requests_only_what_changed() {
    let counting = || {
        CaltrainHost::new(Counting {
            inner: caltrain_data::Caltrain,
            queries: 0,
        })
    };
    let mut r = WebRunner::boot(
        caltrain::build().unwrap(),
        counting(),
        WebDom::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    r.dispatch(view_of(&r, "change-station"), WebEvent::Press)
        .unwrap();
    r.dispatch(view_of(&r, "station-sf"), WebEvent::Press)
        .unwrap();
    assert!(r.advance(30_000.0).error.is_none());
    assert_eq!(
        text_of(&r, "station-name").as_deref(),
        Some("San Francisco")
    );
    let carried = r.carry();
    assert_eq!(carried.slots.len(), 22);

    // The edited plan: unbaked (no compiled data) and with a visible change.
    let edited = contract::compile_path_source(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("app.contract"),
        &caltrain::SOURCE.replace("text \"Caltrain\" ", "text \"Caltrain Live\" "),
    )
    .unwrap();
    let mut again = WebRunner::boot_carrying(
        edited,
        counting(),
        WebDom::with_monospace(),
        Default::default(),
        "/",
        carried,
    )
    .unwrap();
    assert_eq!(
        again.slot("stationId"),
        Some(&Value::some(Value::str("sf")))
    );
    assert_eq!(again.take_router_change().unwrap().url, "/");
    assert_eq!(
        text_of(&again, "station-name").as_deref(),
        Some("San Francisco")
    );
    assert!(
        ids_with_prefix(&again, "dep-sf-south").len() > 3,
        "the boards are San Francisco's"
    );
    let root = again.roots()[0];
    let k = again.kernel();
    let mut stack = vec![root];
    let mut found = false;
    while let Some(id) = stack.pop() {
        let node = k.node(id).unwrap();
        if node.props.str(PropId::Text) == Some("Caltrain Live") {
            found = true;
        }
        stack.extend(node.children());
    }
    assert!(found, "the edit is on screen");

    // A tick after the reload fires the timer cleanly.
    let adv = again.advance(31_000.0);
    assert!(adv.error.is_none(), "{:?}", adv.error);
    assert!(adv.commits > 0, "the ticker runs after reload");
}

/// The events beyond press and change (LLP 1005 §3): hover, focus, blur, and keys.
#[test]
fn hover_focus_and_keys_reach_their_actions() {
    let mut r = WebRunner::boot(
        caltrain::build().unwrap(),
        CaltrainHost::new(caltrain_data::Caltrain),
        WebDom::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    r.dispatch(view_of(&r, "change-station"), WebEvent::Press)
        .unwrap();
    r.act("hoverStation", &[Value::str("sf"), Value::Bool(true)])
        .unwrap();
    assert_eq!(
        r.kernel().find_by_test_id("station-hot-sf").len(),
        1,
        "the hovered row is highlighted"
    );
    r.act("hoverStation", &[Value::str("sf"), Value::Bool(false)])
        .unwrap();
    assert!(
        r.kernel().find_by_test_id("station-hot-sf").is_empty(),
        "the highlight goes when the pointer leaves"
    );
    let search = view_of(&r, "station-search");
    assert!(r.kernel().find_by_test_id("search-hint").is_empty());
    r.dispatch(search, WebEvent::Focus).unwrap();
    r.act("searchKey", &[Value::str("Enter")]).unwrap();
    assert_eq!(
        text_of(&r, "search-hint").as_deref(),
        Some("searching · last key Enter")
    );
    r.dispatch(search, WebEvent::Blur).unwrap();
    assert!(r.kernel().find_by_test_id("search-hint").is_empty());
    // An event on a node without a matching handler is a typed refusal.
    let err = r.dispatch(view_of(&r, "station-name"), WebEvent::Focus);
    assert!(matches!(
        err,
        Err(WebError::NoHandler { event: "focus", .. })
    ));
}

#[test]
fn an_explicit_activity_update_sends_the_changed_state() {
    let mut host = CaltrainHost::new(caltrain_data::Caltrain);
    host.linked = true;
    let mut app = WebRunner::boot(
        caltrain::build().unwrap(),
        host,
        WebDom::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    // A completed start can be used before the asynchronous source snapshot arrives.
    app.act("startTracking", &[]).unwrap();
    let start = app.take_requests().remove(0);
    let payload = std::str::from_utf8(&start.request.body).unwrap();
    assert!(payload.contains("departure"), "{payload}");
    app.fulfill(
        start.ticket,
        Outcome::Response(Response {
            status: 200,
            headers: vec![],
            body: br#"{"id":"train-id"}"#.to_vec(),
        }),
    )
    .unwrap();
    app.act("delayTrain", &[]).unwrap();
    let early = app.take_requests().remove(0);
    let early = std::str::from_utf8(&early.request.body).unwrap();
    assert!(early.contains("\"train-id\""), "{early}");
    app.act("endTracking", &[]).unwrap();
    assert_eq!(app.slot("trainDelay"), Some(&Value::Number(0.0)));
    app.take_requests();

    // Recovering from an active snapshot updates the recovered activity id.
    let mut host = CaltrainHost::new(caltrain_data::Caltrain);
    host.linked = true;
    host.set_activities_json(
        r#"{"activities":[{"id":"train-id","kind":"departure","state":"{}","activityState":"active","token":null}],"frequentPushesEnabled":false}"#,
    );
    let mut app = WebRunner::boot(
        caltrain::build().unwrap(),
        host,
        WebDom::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    app.act("delayTrain", &[]).unwrap();
    let requests = app.take_requests();
    assert_eq!(requests.len(), 1);
    let payload = std::str::from_utf8(&requests[0].request.body).unwrap();
    assert!(payload.contains("Delayed by 10 minutes"), "{payload}");
    assert!(payload.contains("\"train-id\""), "{payload}");
}

/// Before the start's reply names the activity there is nothing to follow
/// again, delay or end: a second Follow would start a second activity, and a
/// delay sent with no id is refused while the screen's delay still grows.
#[test]
fn an_activity_being_started_takes_no_second_start_delay_or_end() {
    let mut host = CaltrainHost::new(caltrain_data::Caltrain);
    host.linked = true;
    let mut app = WebRunner::boot(
        caltrain::build().unwrap(),
        host,
        WebDom::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    app.act("startTracking", &[]).unwrap();
    let start = app.take_requests().remove(0);
    app.act("startTracking", &[]).unwrap();
    app.act("delayTrain", &[]).unwrap();
    app.act("endTracking", &[]).unwrap();
    assert!(app.take_requests().is_empty());
    assert_eq!(app.slot("trainDelay"), Some(&Value::Number(0.0)));
    assert!(ids_with_prefix(&app, "start-activity").is_empty());
    assert!(ids_with_prefix(&app, "delay-train").is_empty());
    app.fulfill(
        start.ticket,
        Outcome::Response(Response {
            status: 200,
            headers: vec![],
            body: br#"{"id":"train-id"}"#.to_vec(),
        }),
    )
    .unwrap();
    assert!(ids_with_prefix(&app, "start-activity").is_empty());
    assert_eq!(ids_with_prefix(&app, "delay-train"), ["delay-train"]);
    app.act("endTracking", &[]).unwrap();
    app.take_requests();
    // After an end, a new start does not address the ended activity.
    app.act("startTracking", &[]).unwrap();
    assert_eq!(app.take_requests().len(), 1);
    app.act("delayTrain", &[]).unwrap();
    assert!(app.take_requests().is_empty());

    app.act("startAlert", &[]).unwrap();
    app.take_requests();
    assert!(ids_with_prefix(&app, "start-alert").is_empty());
    app.act("startAlert", &[]).unwrap();
    assert!(app.take_requests().is_empty());
}

#[test]
fn service_alert_controls_end_their_own_activity_after_recovery() {
    let mut host = CaltrainHost::new(caltrain_data::Caltrain);
    host.linked = true;
    let mut app = WebRunner::boot(
        caltrain::build().unwrap(),
        host,
        WebDom::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    app.act("startAlert", &[]).unwrap();
    let start = app.take_requests().remove(0);
    let payload = std::str::from_utf8(&start.request.body).unwrap();
    assert!(payload.contains("service-alert"), "{payload}");
    app.fulfill(
        start.ticket,
        Outcome::Response(Response {
            status: 200,
            headers: vec![],
            body: br#"{"id":"alert-id"}"#.to_vec(),
        }),
    )
    .unwrap();
    app.act("endAlert", &[]).unwrap();
    let end = app.take_requests().remove(0);
    assert!(std::str::from_utf8(&end.request.body)
        .unwrap()
        .contains("alert-id"));
    assert_eq!(app.slot("alertStarted"), Some(&Value::Bool(false)));

    let mut host = CaltrainHost::new(caltrain_data::Caltrain);
    host.linked = true;
    host.set_activities_json(
        r#"{"activities":[{"id":"train-id","kind":"departure","state":"{}","activityState":"active","token":null},{"id":"recovered-alert","kind":"service-alert","state":"{}","activityState":"active","token":null}],"frequentPushesEnabled":false}"#,
    );
    let mut app = WebRunner::boot(
        caltrain::build().unwrap(),
        host,
        WebDom::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    app.act("endAlert", &[]).unwrap();
    let end = app.take_requests().remove(0);
    let payload = std::str::from_utf8(&end.request.body).unwrap();
    assert!(payload.contains("recovered-alert"), "{payload}");
    assert!(!payload.contains("train-id"), "{payload}");
}
