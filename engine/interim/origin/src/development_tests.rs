//! The development entries on [`Collecting`] that need no compiler: a title typed through
//! [`Collecting::type_from_host`] and an add through the ordinary dispatch reach the door as
//! one edit and the read its answer demands, and a publication left due is run before the
//! entry returns. The seed is an entry that skips the publish.

use super::*;
use exact_collection_api::origin::OriginInterim;
use exact_collection_door::OriginPort;
use exact_engine_calls::{AppSources, CapturedAppSources};
use exact_runner::{Answer, DataError, DataSource, InFlight, Request, Store, Target};

#[derive(Default)]
struct KeepsReply {
    token: Option<u64>,
    delivered: bool,
}

impl DataSource for KeepsReply {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        unreachable!()
    }

    fn answer_for(
        &mut self,
        target: Target,
        _: &mut Store,
        source: &str,
        args: &[Value],
    ) -> Result<Answer, DataError> {
        assert_eq!((source, args), ("heading", &[Value::str("shared")][..]));
        let url = format!("https://example.test/{}", target.text());
        Ok(Answer::Later(Request::get(&url).independent_http(4096)))
    }

    fn parse_for(
        &mut self,
        target: Target,
        _: &mut Store,
        source: &str,
        args: &[Value],
        outcome: Outcome,
    ) -> Result<Answer, DataError> {
        assert_eq!((source, args), ("heading", &[Value::str("shared")][..]));
        let Outcome::Response(reply) = outcome else {
            panic!("a response for {target:?}");
        };
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, target.text().as_bytes());
        Ok(Value::str(&format!("{} answered", target.text())).into())
    }

    fn timer_before_reply(
        &mut self,
        _: &Store,
        in_flight: InFlight<'_>,
        fetch: Option<u64>,
    ) -> Option<(u64, Request)> {
        assert_eq!(in_flight.target, Target::Resource(1));
        assert_eq!(in_flight.source, "heading");
        assert_eq!(in_flight.args, &[Value::str("shared")]);
        assert_eq!(in_flight.fetch, Some(11));
        assert_eq!(in_flight.continuation, Some(19));
        assert_eq!(fetch, Some(13));
        Some((19, Request::continuation(23)))
    }

    fn keep_sent(&mut self, _: &Store, kept: &[InFlight<'_>], refused: bool) -> Vec<Option<u64>> {
        let Some(request) = kept.first() else {
            return vec![];
        };
        assert_eq!(kept.len(), 1);
        assert!(!refused);
        self.token = request.continuation;
        vec![self.token]
    }

    fn module_delivery(
        &mut self,
        _: &mut Store,
        token: u64,
        outcome: Outcome,
    ) -> Result<Option<exact_runner::Request>, DataError> {
        assert_eq!(Some(token), self.token);
        assert!(matches!(outcome, Outcome::Response(reply) if reply.body == b"first"));
        self.delivered = true;
        Ok(Some(exact_runner::Request::continuation(token)))
    }

    fn module_landed(
        &mut self,
        _: &mut Store,
        token: u64,
        outcome: Outcome,
    ) -> Result<(), DataError> {
        assert!(self.delivered);
        assert_eq!(Some(token), self.token.take());
        assert!(matches!(outcome, Outcome::Response(reply) if reply.body == b"last"));
        Ok(())
    }
}

impl TicketHistory for KeepsReply {
    fn finished_ticket(&mut self, _: Ticket, _: Verdict) {}
    fn ticket_verdict(&self, _: Ticket) -> Option<Verdict> {
        None
    }
    #[cfg(exact_app_calls)]
    fn keep_finished_tickets(&self) -> bool {
        false
    }
    #[cfg(exact_app_calls)]
    fn visit_ticket(&self) {}
}

impl Answering for KeepsReply {
    type Clock = ();
    const CALLS: bool = true;

    fn fresh() -> Self {
        Self::default()
    }
    fn issued(&mut self, _: &RequestOut, _: &InterimCapability) -> bool {
        false
    }
    fn released(&mut self) -> Vec<Call<InterimCapability>> {
        Vec::new()
    }
    fn land(&mut self, _: &Plan, _: Ticket, reply: Reply) -> Result<Outcome, String> {
        http(reply)
    }
    fn wrote(_: &mut Runner<Self>, _: Verdict, _: &mut Vec<exact_engine_api::Write>) {}
}

impl Application for KeepsReply {
    fn wrote_from<S: DataSource>(
        _: &mut Runner<S>,
        _: fn(&mut S) -> &mut Self,
        _: Verdict,
        _: &mut Vec<exact_engine_api::Write>,
    ) {
    }
}

#[test]
fn the_application_that_keeps_a_request_receives_both_completion_hooks() {
    let mut source = OriginSource::<KeepsReply>::default();
    let mut store = Store::new("", []);
    let kept = InFlight {
        target: Target::Resource(0),
        source: "heading",
        args: &[],
        fetch: None,
        continuation: Some(19),
    };
    assert_eq!(source.keep_sent(&store, &[kept], false), [Some(19)]);
    let reply = |body: &[u8]| {
        Outcome::Response(exact_runner::Response {
            status: 200,
            headers: vec![],
            body: body.to_vec(),
        })
    };
    let next = source
        .module_delivery(&mut store, 19, reply(b"first"))
        .unwrap();
    assert_eq!(next.and_then(|request| request.continuation), Some(19));
    source
        .module_landed(&mut store, 19, reply(b"last"))
        .unwrap();
    assert_eq!(source.application.token, None);
}

#[test]
fn the_application_receives_the_target_of_each_resource_using_the_same_source() {
    let source = r#"shape Note
  id: string
  title: string
collection notes: Note key id origin
  order (id)
component Notes
  resource first = heading("shared") as shape string else empty()
  resource second = heading("shared") as shape string else empty()
  view
    column
      text first
      text second
      list virtualized=true height=192 estimated-item-height=48
        for n in notes
          text n.title height=48
"#;
    let (_dir, app) = compiled_from(source);
    let plan = CollectionPlan::decode_flat(&app.envelope, Admission::Open).unwrap();
    let selection = CollectionLinks::FLAT.select(plan).unwrap();
    let mut engine = Collecting::<KeepsReply>::opened_with_application(
        selection,
        7,
        exact_engine_interim::DEFAULT_VIEWPORT,
        origin(),
        |plan, _| {
            let compiled =
                exact_engine_interim::Compiled::mapped(plan, &app.map, app.directory.clone())?;
            Calling::compiled(&compiled, 7)
        },
    )
    .unwrap();
    engine.open("/").unwrap();
    let mut work = engine.take_work();
    assert_eq!(work.len(), 2, "{work:?}");
    work.sort_by(|a, b| a.url.cmp(&b.url));
    for (index, work) in work.into_iter().enumerate().rev() {
        let target = Target::Resource(index).text();
        assert_eq!(work.url, format!("https://example.test/{target}"));
        let reply = Reply::Response {
            status: 200,
            headers: vec![],
            body: target.into_bytes(),
        };
        assert_eq!(engine.deliver(&work.capability, reply), Verdict::Accepted);
    }
    assert_eq!(
        engine.interim().screen().unwrap(),
        ["Resource(0) answered", "Resource(1) answered"]
    );
}

#[test]
fn the_application_receives_the_timer_and_its_in_flight_request() {
    let mut source = OriginSource::<KeepsReply>::default();
    let store = Store::new("", []);
    let in_flight = InFlight {
        target: Target::Resource(1),
        source: "heading",
        args: &[Value::str("shared")],
        fetch: Some(11),
        continuation: Some(19),
    };
    assert_eq!(
        source.timer_before_reply(&store, in_flight, Some(13)),
        Some((19, Request::continuation(23)))
    );
}

type RequestIdentity = (Target, Option<u64>, Vec<Value>);

#[derive(Default)]
struct RequestSet {
    asked: u64,
    extra: Option<Request>,
    parsed: Vec<RequestIdentity>,
    last_forgotten: Vec<RequestIdentity>,
    bound: bool,
    aborted: Vec<u64>,
}

impl DataSource for RequestSet {
    fn app_id(&self) -> &str {
        APP
    }

    fn bind(&mut self, plan: &Plan) {
        assert_eq!(plan.app_id, APP);
        assert!(!std::mem::replace(&mut self.bound, true));
    }

    fn take_aborted(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.aborted)
    }

    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        unreachable!("the fixture answers with a request set")
    }

    fn answer_for(
        &mut self,
        target: Target,
        _: &mut Store,
        source: &str,
        args: &[Value],
    ) -> Result<Answer, DataError> {
        assert_eq!((target, source), (Target::Resource(0), "heading"));
        let [Value::Number(version)] = args else {
            panic!("expected the resource version, got {args:?}");
        };
        let mut request = |part| {
            self.asked += 1;
            let mut out = Request::get(&format!("https://example.test/{version}/{part}"))
                .independent_http(4096);
            out.fetch = Some(self.asked);
            out
        };
        let first = request(1);
        self.extra = Some(request(2));
        Ok(Answer::Later(first))
    }

    fn more_for(&mut self, target: Target) -> Vec<Request> {
        assert_eq!(target, Target::Resource(0));
        self.extra.take().into_iter().collect()
    }

    fn parse_fetch_for(
        &mut self,
        target: Target,
        fetch: Option<u64>,
        _: &mut Store,
        source: &str,
        args: &[Value],
        outcome: Outcome,
    ) -> Result<Option<Answer>, DataError> {
        assert_eq!(source, "heading");
        if matches!(
            outcome,
            Outcome::Failed {
                kind: exact_runner::FailureKind::Aborted,
                ..
            }
        ) {
            assert_eq!(fetch, Some(2));
            self.parsed.push((target, fetch, args.to_vec()));
            return Ok(None);
        }
        let Outcome::Response(reply) = outcome else {
            panic!("expected a reply for {fetch:?}");
        };
        let fetch_id = fetch.expect("the application fetch ID must reach its parser");
        assert_eq!(reply.status, 200);
        self.parsed.push((target, fetch, args.to_vec()));
        if reply.body == b"0" {
            return Ok(None);
        }
        if reply.body == b"same" {
            return Ok(Some(Value::str("one").into()));
        }
        assert_eq!(reply.body, fetch_id.to_string().as_bytes());
        Ok((fetch_id % 2 == 1).then(|| Value::str(&format!("Answer {fetch_id}")).into()))
    }

    fn forgotten(&mut self, _: &Store, in_flight: &[InFlight<'_>]) {
        self.last_forgotten = in_flight
            .iter()
            .map(|work| {
                assert_eq!(work.source, "heading");
                (work.target, work.fetch, work.args.to_vec())
            })
            .collect();
    }
}

impl TicketHistory for RequestSet {
    fn finished_ticket(&mut self, _: Ticket, _: Verdict) {}
    fn ticket_verdict(&self, _: Ticket) -> Option<Verdict> {
        None
    }
    #[cfg(exact_app_calls)]
    fn keep_finished_tickets(&self) -> bool {
        false
    }
    #[cfg(exact_app_calls)]
    fn visit_ticket(&self) {}
}

impl Answering for RequestSet {
    type Clock = <CapturedAppSources<false, true> as Answering>::Clock;
    const CALLS: bool = false;
    const LEGACY_CLOCK: bool = false;
    const CAPTURES_SHOWN: bool = true;

    fn fresh() -> Self {
        Self::default()
    }
    fn issued(&mut self, _: &RequestOut, _: &InterimCapability) -> bool {
        false
    }
    fn released(&mut self) -> Vec<Call<InterimCapability>> {
        Vec::new()
    }
    fn land(&mut self, _: &Plan, _: Ticket, reply: Reply) -> Result<Outcome, String> {
        http(reply)
    }
    fn wrote(_: &mut Runner<Self>, _: Verdict, _: &mut Vec<exact_engine_api::Write>) {}
}

impl Application for RequestSet {
    fn wrote_from<S: DataSource>(
        _: &mut Runner<S>,
        _: fn(&mut S) -> &mut Self,
        _: Verdict,
        _: &mut Vec<exact_engine_api::Write>,
    ) {
    }
}

impl CapturesShown for RequestSet {}

fn request_set(app_id: &str) -> Collecting<RequestSet> {
    struct Measure;
    impl Platform for Measure {
        fn measure(&self, text: &str, size: f32, _: f32) -> Metrics {
            Metrics {
                width: text.chars().count() as f32 * size,
                height: size,
                baseline: size,
            }
        }
    }

    let source = r#"shape Note
  id: string
  title: string
collection notes: Note key id origin
  order (id)
component Notes
  state version = 0
  resource title = heading(version) as shape string else empty()
  action change
    version = 1
  action reload
    refresh title
  view
    column
      text title
      button "Change" press=change testId="change"
      button "Reload" press=reload testId="reload"
      if !pending(title) && !current(title)
        text "Aborted" testId="aborted"
      list virtualized=true height=192 estimated-item-height=48
        for n in notes
          text n.title height=48
"#;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.contract");
    std::fs::write(&path, source).unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        format!(r#"{{"app":{{"id":{app_id:?},"name":"Notes"}}}}"#),
    )
    .unwrap();
    let app = contract::compile_path_collection_mapped(&path).unwrap();
    assert_eq!(app.plan.plan().app_id, app_id);
    let plan = CollectionPlan::decode_flat(&app.envelope, Admission::Open).unwrap();
    let selection = CollectionLinks::FLAT.select(plan).unwrap();
    let viewport = exact_engine_interim::DEFAULT_VIEWPORT;
    Collecting::<RequestSet>::opened_with_application(
        selection,
        7,
        viewport,
        origin(),
        |plan, _| {
            Calling::from_plan_inputs::<true>(
                &plan.encode(),
                7,
                Box::new(Measure),
                viewport,
                exact_engine_interim::Links::ALL,
            )
        },
    )
    .unwrap()
}

#[test]
fn a_collection_refuses_a_plan_for_another_application_source() {
    let mut engine = request_set("dev.exact.other");
    let why = engine.open("/").unwrap_err();
    let why = format!("{why:?}");
    assert!(
        why.contains("dev.exact.other") && why.contains(APP),
        "{why}"
    );
    assert!(engine.take_work().is_empty());
}

#[test]
fn a_collection_preserves_the_application_input_policy() {
    let mut engine = request_set(APP);
    engine.open("/").unwrap();
    assert_eq!(
        engine.post(Event::Clock { by_ms: Some(5.0) }),
        Verdict::AppRefused
    );
    assert_eq!(engine.run(), Verdict::Idle);
    assert_eq!(engine.runner().unwrap().now_ms(), 0.0);
    let revision = engine.take_revision().unwrap().unwrap();
    let h = revision.header;
    let ack = Acknowledgement::new(h.session, h.revision, h.generation);
    assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
    let node = node(&mut engine, "change");
    let displayed = revision.nodes.iter().find(|row| row.node == node).unwrap();
    let identity = engine.shown_identity();
    let press = Event::Press { node };
    let mut foreign = identity;
    foreign.construction.session += 1;
    assert_eq!(
        engine.post_shown(foreign, h.revision, displayed.generation, press.clone()),
        Verdict::WrongSession
    );
    assert_eq!(
        engine.runner().unwrap().slot("version"),
        Some(&Value::Number(0.))
    );
    assert_eq!(
        engine.post_shown(identity, h.revision, displayed.generation, press),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(
        engine.runner().unwrap().slot("version"),
        Some(&Value::Number(1.))
    );
}

#[test]
fn a_fetch_aborted_before_the_first_drain_never_leaves_the_engine() {
    let mut engine = request_set(APP);
    engine.open("/").unwrap();
    engine
        .engine
        .selected_runner()
        .unwrap()
        .data()
        .application
        .aborted
        .push(2);
    let work = engine.take_work();
    assert_eq!(work.len(), 1);
    assert_eq!(work[0].url, "https://example.test/0/1");
    assert_eq!(
        engine.runner().unwrap().data_ref().application.parsed.len(),
        1
    );
}

#[test]
fn an_abort_is_visible_to_sync_and_counts_as_run_work() {
    for sync in [false, true] {
        let mut engine = request_set(APP);
        engine.open("/").unwrap();
        present(&mut engine);
        assert!(engine
            .interim()
            .screen()
            .unwrap()
            .iter()
            .all(|text| text != "Aborted"));
        let [first, second]: [_; 2] = engine.take_work().try_into().unwrap();
        assert_eq!(
            engine.deliver(
                &first.capability,
                Reply::Response {
                    status: 200,
                    headers: vec![],
                    body: b"0".to_vec(),
                }
            ),
            Verdict::Accepted
        );
        engine
            .engine
            .selected_runner()
            .unwrap()
            .data()
            .application
            .aborted
            .push(2);
        let from = engine.next_turn_index();
        if sync {
            assert_ne!(node(&mut engine, "aborted"), 0);
        } else {
            assert_eq!(engine.run(), Verdict::Accepted);
            assert_eq!(engine.run(), Verdict::Idle);
        }
        let [abort]: [_; 1] = engine.turns(from).try_into().unwrap();
        assert_eq!(
            abort.cause,
            Cause::Deliver(Collecting::<RequestSet>::info(&second.capability).ticket)
        );
        assert!(engine
            .interim()
            .screen()
            .unwrap()
            .iter()
            .any(|text| text == "Aborted"));
    }
}

#[test]
fn an_application_can_abort_the_second_fetch_of_a_collection_request_set() {
    abort_second_fetch(false, false);
    abort_second_fetch(true, false);
    abort_second_fetch(false, true);
}

fn abort_second_fetch(run_before_reply: bool, recorded: bool) {
    let mut engine = request_set(APP);
    engine.open("/").unwrap();
    let work = engine.take_work();
    assert_eq!(work.len(), 2);
    engine
        .engine
        .selected_runner()
        .unwrap()
        .data()
        .application
        .aborted
        .push(2);
    let first = Collecting::<RequestSet>::info(&work[0].capability).ticket;
    let second = Collecting::<RequestSet>::info(&work[1].capability).ticket;
    let before_late = engine.interim().screen().unwrap();
    let from = engine.next_turn_index();
    if run_before_reply {
        engine.run();
        assert_eq!(engine.take_cancelled(), [second]);
    }
    let late = Reply::Response {
        status: 200,
        headers: vec![],
        body: b"2".to_vec(),
    };
    if recorded {
        assert_eq!(
            engine.deliver_recorded(&work[1].capability, late, |_| panic!("late reply admitted")),
            Err(Verdict::Cancelled),
        );
    } else {
        assert_eq!(
            engine.deliver(&work[1].capability, late),
            Verdict::Cancelled
        );
    }
    if !run_before_reply {
        assert_eq!(engine.take_cancelled(), [second]);
    }
    assert!(engine.take_cancelled().is_empty());
    let runner = engine.runner().unwrap();
    assert!(runner.holds(first));
    assert!(!runner.holds(second));
    assert_eq!(
        runner.data_ref().application.parsed,
        [(Target::Resource(0), Some(2), vec![Value::Number(0.)])]
    );
    assert_eq!(engine.interim().screen().unwrap(), before_late);
    let turns = engine.turns(from);
    assert_eq!(turns.len(), if recorded { 1 } else { 2 });
    assert_eq!(turns[0].cancelled, [second]);
    if !recorded {
        assert_eq!(turns[1].cause, Cause::Deliver(second));
        assert_eq!(turns[1].verdict, Verdict::Cancelled);
        assert!(turns[1].writes.is_empty());
    }
    assert_eq!(
        engine.deliver(
            &work[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![],
                body: b"1".to_vec(),
            },
        ),
        Verdict::Accepted
    );
    assert_eq!(
        engine.interim().screen().unwrap(),
        ["Answer 1", "Change", "Reload"]
    );
}

#[test]
fn an_application_request_set_keeps_fetch_identity_through_change_and_refresh() {
    let mut engine = request_set(APP);
    engine.open("/").unwrap();
    assert!(engine.runner().unwrap().data_ref().application.bound);
    let pair = |engine: &mut Collecting<RequestSet>, version, forced| {
        let work: [Work<Capability>; 2] = engine
            .take_work()
            .try_into()
            .expect("answer_for and more_for must both reach the engine door");
        for (i, request) in work.iter().enumerate() {
            assert_eq!(
                request.url,
                format!("https://example.test/{version}/{}", i + 1)
            );
            assert_eq!(request.forced, forced);
        }
        work.map(|work| work.capability)
    };
    let reply = |fetch: u64| Reply::Response {
        status: 200,
        headers: vec![],
        body: fetch.to_string().into_bytes(),
    };
    let press = |engine: &mut Collecting<RequestSet>, test_id| {
        let node = node(engine, test_id);
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
    };
    let identity = |fetch, version| {
        (
            Target::Resource(0),
            Some(fetch),
            vec![Value::Number(version)],
        )
    };

    let first = pair(&mut engine, 0, false);
    assert_eq!(engine.deliver(&first[1], reply(2)), Verdict::Accepted);
    assert_eq!(
        engine.runner().unwrap().data_ref().application.parsed,
        [identity(2, 0.)]
    );
    press(&mut engine, "change");
    let changed = pair(&mut engine, 1, false);
    assert_eq!(engine.deliver(&first[0], reply(1)), Verdict::Cancelled);
    assert_eq!(
        engine
            .runner()
            .unwrap()
            .data_ref()
            .application
            .last_forgotten,
        [identity(3, 1.), identity(4, 1.)]
    );

    press(&mut engine, "reload");
    let refreshed = pair(&mut engine, 1, true);
    assert_eq!(
        engine
            .runner()
            .unwrap()
            .data_ref()
            .application
            .last_forgotten,
        [identity(5, 1.), identity(6, 1.)]
    );
    assert_eq!(engine.deliver(&changed[0], reply(3)), Verdict::Cancelled);
    assert_eq!(engine.deliver(&changed[1], reply(4)), Verdict::Cancelled);
    assert_eq!(engine.deliver(&refreshed[1], reply(6)), Verdict::Accepted);
    assert_eq!(engine.deliver(&refreshed[0], reply(5)), Verdict::Accepted);
    assert_eq!(
        engine.runner().unwrap().data_ref().application.parsed,
        [identity(2, 0.), identity(6, 1.), identity(5, 1.)]
    );
    assert_eq!(
        engine.interim().screen().unwrap(),
        ["Answer 5", "Change", "Reload"]
    );
}

const APP: &str = "dev.exact.notes";
pub(super) const NOTES: &str = r#"shape Note
  id: string
  title: string
collection notes: Note key id origin
  order (id)
component Notes
  state draft = ""
  action typeTitle(v: string)
    draft = v
  action add
    write notes.add(Note(title=draft))
  view
    column
      input value=draft input=typeTitle aria-label="New title" testId="draft"
      button "Add note" press=add testId="add"
      list virtualized=true height=384 estimated-item-height=48 testId="notes"
        for n in notes
          row height=48 testId=`row-${n.id}`
            text n.title
"#;

type Typing = fn(&mut Collecting, &str, String) -> Result<Option<bool>, Verdict>;

/// The seed: the inner engine's typing, with no publication after it.
fn unpublished(me: &mut Collecting, test_id: &str, text: String) -> Result<Option<bool>, Verdict> {
    me.engine.type_from_host(test_id, text)
}

fn compiled() -> (tempfile::TempDir, contract::CompiledCollection) {
    compiled_from(NOTES)
}

/// `source` compiled as an app's `app.contract`, with its development map.
pub(super) fn compiled_from(source: &str) -> (tempfile::TempDir, contract::CompiledCollection) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.contract"), source).unwrap();
    let app = contract::compile_path_collection_mapped(&dir.path().join("app.contract"));
    (dir, app.unwrap())
}

/// An engine opened from `app` with its map, as the development package's
/// `Development::compiled` opens one.
pub(super) fn mapped(app: &contract::CompiledCollection) -> Collecting {
    mapped_at(app, origin()).unwrap()
}

/// [`mapped`] under `origin`, or why the envelope does not open.
pub(super) fn mapped_at(
    app: &contract::CompiledCollection,
    origin: Origin,
) -> Result<Collecting, String> {
    let directory = app.directory.clone();
    let inner = |plan, _: &CollectionPlan| {
        let compiled = exact_engine_interim::Compiled::mapped(plan, &app.map, directory)?;
        Calling::compiled(&compiled, 7)
    };
    let viewport = exact_engine_interim::DEFAULT_VIEWPORT;
    Collecting::opened(&app.envelope, 7, viewport, origin, inner)
}

pub(super) fn origin() -> Origin {
    let mut next = 0u8;
    let draws = Draws::Live(Box::new(move || {
        next += 1;
        [next; 16]
    }));
    let app_id = APP.into();
    Origin {
        app_id,
        epoch: 1,
        draws,
    }
}

/// The port the door's work is answered by, over the catalog the plan declares.
pub(super) fn port(app: &contract::CompiledCollection) -> OriginInterim<'static> {
    let catalog = Box::leak(Box::new(descriptor(&app.plan, APP).unwrap()));
    OriginInterim::admit(catalog, APP, "notes").unwrap()
}

pub(super) fn present<A: Application>(engine: &mut Collecting<A>) {
    while let Some(revision) = engine.take_revision().unwrap() {
        let h = revision.header;
        let shown = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    }
}

/// Answer every released item until none is released; the kinds answered, in order.
pub(super) fn serve<A: Application>(
    engine: &mut Collecting<A>,
    port: &mut OriginInterim<'static>,
) -> Vec<CollectionKind> {
    let mut kinds = Vec::new();
    loop {
        let work = engine.take_collection_work();
        if work.is_empty() {
            return kinds;
        }
        for CollectionWork { capability, op } in work {
            kinds.push(op.kind());
            let reply = match op {
                CollectionOp::Open { app_id, name } => {
                    CollectionReply::Opened(port.open(&app_id, &name))
                }
                CollectionOp::Edit(edit) => CollectionReply::Edited(port.edit(edit)),
                CollectionOp::Read { from, limit } => {
                    CollectionReply::Read(port.read(&from, false, limit))
                }
                CollectionOp::Replace { .. } | CollectionOp::CommitPage(_) => {
                    panic!("an origin collection replaces nothing and commits no page")
                }
            };
            assert_eq!(
                engine.deliver_collection(&capability, reply),
                Verdict::Accepted
            );
            present(engine);
        }
    }
}

/// Type `title` into the draft and press add, as a host does.
pub(super) fn typed(engine: &mut Collecting, title: &str) {
    let typed = engine.type_from_host("draft", title.into());
    assert_eq!(typed, Ok(Some(false)));
    let add = node(engine, "add");
    assert_eq!(engine.post(Event::Press { node: add }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    present(engine);
}

fn node<A: Application>(engine: &mut Collecting<A>, test_id: &str) -> Node {
    let find = Question::Find {
        test_id: test_id.into(),
    };
    match engine.sync(find) {
        Ok(Answered::Node(Some(node))) => node,
        other => panic!("find {test_id}: {other:?}"),
    }
}

#[test]
fn an_equal_app_reply_records_the_resource_without_retrying_owed_rows() {
    app_reply_with_owed_rows::<AppSources>(
        "label != \"ready\" && !failed(label)",
        label_reply("one"),
        None,
    );
}

#[test]
fn an_unrelated_action_status_read_adds_no_publication_attempt() {
    app_reply_with_owed_rows::<AppSources>("label != \"ready\"", label_reply("one"), None);
}

#[test]
fn a_wrong_type_reply_reports_refusal_and_publishes_owed_rows() {
    app_reply_with_owed_rows::<AppSources>(
        "!failed(label)",
        Reply::Called(Ok(Value::Number(12.).to_bytes())),
        Some(Verdict::Accepted),
    );
}

#[test]
fn a_changed_app_reply_retries_the_owed_collection_failure() {
    app_reply_with_owed_rows::<AppSources>(
        "label != \"ready\" && !failed(label)",
        label_reply("ready"),
        Some(Verdict::Accepted),
    );
}

#[test]
fn an_equal_app_reply_retries_owed_rows_when_the_resource_status_changes() {
    for read in ["pending(label)", "!current(label)"] {
        app_reply_with_owed_rows::<CapturedAppSources<false, true>>(
            read,
            label_reply("one"),
            Some(Verdict::Accepted),
        );
    }
}

#[test]
fn an_app_failure_with_the_same_value_retries_the_owed_collection_failure_once() {
    let failed = || {
        Reply::Called(Err(CallFailure {
            kind: CallFailureKind::Unavailable,
            message: "heading is unavailable".into(),
        }))
    };
    app_reply_with_owed_rows::<AppSources>("!failed(label)", failed(), Some(Verdict::Accepted));
    app_reply_with_owed_rows::<AppSources>(
        "pending(label) || current(label) || failed(label)",
        failed(),
        Some(Verdict::CommitRefused),
    );
}

fn label_reply(label: &str) -> Reply {
    Reply::Called(Ok(Value::str(label).to_bytes()))
}

fn app_reply_with_owed_rows<A: Application>(
    trap_when: &str,
    answer: Reply,
    retry: Option<Verdict>,
) {
    for retained in [1, 8] {
        app_reply_with_retained_rows::<A>(trap_when, answer.clone(), retry, retained);
    }
}

fn app_reply_with_retained_rows<A: Application>(
    trap_when: &str,
    answer: Reply,
    retry: Option<Verdict>,
    retained: usize,
) {
    let source = format!(
        r#"shape Note
  id: string
  title: string
collection notes: Note key id origin
  order (id)
component Notes
  state requested = false
  state armed = true
  state zero = 0
  resource label = heading(requested) as shape string else empty()
  action refresh
    requested = true
  action repeat
    if failed(notes)
      armed = false
    refresh label
  action add
    write saved = notes.add(Note(title=label))
  action disarm
    armed = false
  action check
    if pending(label)
      zero = zero
  view
    column
      text label
      button "Refresh" press=refresh testId="refresh"
      button "Repeat" press=repeat testId="repeat"
      button "Add" press=add testId="add"
      button "Disarm" press=disarm testId="disarm"
      button "Check" press=check testId="check"
      if pending(label)
        text "Loading label"
      if armed
        if failed(notes)
          if {trap_when}
            for i in range(1 / zero) key=i
              text "never"
      if failed(notes)
        text "Collection failed"
      if failed(label)
        text "Label failed"
      list virtualized=true height=192 estimated-item-height=48
        for n in notes
          text n.title height=48
"#
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.contract");
    std::fs::write(&path, source).unwrap();
    std::fs::write(
        dir.path().join("app.ts"),
        "export function heading(_: boolean): string { return 'one'; }",
    )
    .unwrap();
    let app = contract::compile_path_collection_mapped(&path).unwrap();
    let plan = CollectionPlan::decode_flat(&app.envelope, Admission::Open).unwrap();
    let selection = CollectionLinks::FLAT.select(plan).unwrap();
    let viewport = exact_engine_interim::DEFAULT_VIEWPORT;
    let mut engine =
        Collecting::<A>::opened_with_application(selection, 7, viewport, origin(), |plan, _| {
            let compiled =
                exact_engine_interim::Compiled::mapped(plan, &app.map, app.directory.clone())?;
            Calling::compiled(&compiled, 7)
        })
        .unwrap();
    let mut port = port(&app);
    engine.open("/").unwrap();
    present(&mut engine);
    assert_eq!(
        serve(&mut engine, &mut port),
        [CollectionKind::Open, CollectionKind::Read]
    );
    let first = engine.take_calls().pop().unwrap();
    assert!(
        engine.runner().unwrap().origin_reply_status().is_none(),
        "healthy collections skip the reply resource lookup"
    );
    assert_eq!(
        engine.deliver(&first.capability, label_reply("one")),
        Verdict::Accepted
    );
    let press = |engine: &mut Collecting<A>, id| {
        let node = node(engine, id);
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted, "{id}");
        present(engine);
    };
    let check = node(&mut engine, "check");
    let quiet_turn = |engine: &mut Collecting<A>| {
        assert_eq!(engine.post(Event::Press { node: check }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
    };
    for _ in 0..retained {
        press(&mut engine, "add");
        assert_eq!(
            serve(&mut engine, &mut port).first(),
            Some(&CollectionKind::Edit)
        );
    }
    let rows = engine.runner().unwrap().slot("notes");
    assert!(matches!(rows, Some(Value::List(rows)) if rows.len() == retained));
    press(&mut engine, "refresh");
    let calls = engine.take_calls();
    let [echo] = calls.as_slice() else {
        panic!("one refresh call")
    };
    assert_eq!(
        Value::from_bytes(&echo.args).unwrap(),
        Value::list(vec![Value::Bool(true)])
    );

    port.uncertain_next(exact_collection_api::origin::Uncertain::Applied);
    press(&mut engine, "add");
    let work = engine.take_collection_work();
    let [CollectionWork {
        capability,
        op: CollectionOp::Edit(edit),
    }] = work.as_slice()
    else {
        panic!("one edit")
    };
    let collection_answer = CollectionReply::Edited(port.edit(edit.clone()));
    assert_eq!(
        engine.deliver_collection(capability, collection_answer),
        Verdict::CommitRefused
    );
    let from = engine.next_turn_index();
    quiet_turn(&mut engine);
    let turns = engine.turns(from);
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[1].verdict, Verdict::CommitRefused);
    let before = engine.runner().unwrap().slot("notes").unwrap().clone();

    assert!(engine.runner().unwrap().origin_reply_status().is_some());
    let from = engine.next_turn_index();
    let publications = engine.counts().publications;
    let wrong_type = matches!(&answer, Reply::Called(Ok(bytes)) if
        matches!(Value::from_bytes(bytes), Ok(Value::Number(_))));
    assert_eq!(
        engine.deliver(&echo.capability, answer.clone()),
        if wrong_type {
            Verdict::ReplyRefused
        } else {
            Verdict::Accepted
        }
    );
    if wrong_type {
        assert!(engine
            .interim()
            .detail(from)
            .unwrap()
            .refusal
            .as_deref()
            .unwrap()
            .contains("declared type"));
    }
    assert_eq!(
        engine.counts().publications - publications,
        usize::from(retry.is_some()),
        "{trap_when}, {retained} retained rows"
    );
    let turns = engine.turns(from);
    let ticket = Collecting::<A>::collection_info(capability).ticket;
    if let Some(retry) = retry {
        assert_eq!(
            turns.len(),
            2,
            "a changed app reply must retry the owed publication"
        );
        assert_eq!(turns[1].cause, Cause::Deliver(ticket));
        assert_eq!(turns[1].verdict, retry, "{trap_when}");
        let screen = engine.interim().screen().unwrap();
        let label = if answer == label_reply("ready") {
            "ready"
        } else {
            "one"
        };
        assert!(screen.iter().any(|text| text == label));
        assert_eq!(
            screen.iter().any(|text| text == "Collection failed"),
            retry == Verdict::Accepted,
        );
        if wrong_type {
            assert!(screen.iter().any(|text| text == "Label failed"));
        }
        if matches!(answer, Reply::Called(Err(_))) {
            assert!(screen.iter().any(|text| text == "Label failed"));
            assert_eq!(
                engine.runner().unwrap().resource("label"),
                Some(&Value::str("one"))
            );
            let from = engine.next_turn_index();
            press(&mut engine, "repeat");
            assert_eq!(engine.turns(from).len(), 1);
            let [again]: [_; 1] = engine.take_calls().try_into().expect("one repeated call");
            assert_eq!(
                engine.runner().unwrap().origin_reply_status().is_some(),
                retry == Verdict::CommitRefused,
                "the publication is still owed after a refused retry"
            );
            let from = engine.next_turn_index();
            let publications = engine.counts().publications;
            assert_eq!(engine.deliver(&again.capability, answer), Verdict::Accepted);
            assert_eq!(engine.turns(from).len(), 1);
            assert_eq!(engine.counts().publications, publications);
            assert_eq!(engine.interim().screen().unwrap(), screen);
        }
        if retry == Verdict::Accepted {
            return;
        }
    } else {
        assert_eq!(
            turns.len(),
            1,
            "an equal app reply retried the owed publication"
        );
        assert_eq!(turns[0].writes.len(), 1);
        assert_eq!(turns[0].writes[0].slot, "label");
        assert_eq!(turns[0].writes[0].value, r#""one""#);
    }
    assert_eq!(engine.runner().unwrap().slot("notes"), Some(&before));

    let from = engine.next_turn_index();
    quiet_turn(&mut engine);
    assert_eq!(engine.turns(from).len(), 1, "the reply cleared the refusal");
    assert_eq!(engine.runner().unwrap().slot("notes"), Some(&before));

    let from = engine.next_turn_index();
    press(&mut engine, "disarm");
    let turns = engine.turns(from);
    assert_eq!(
        turns.len(),
        2,
        "a slot write must still retry the publication"
    );
    assert_eq!(turns[1].verdict, Verdict::Accepted);
    assert_eq!(turns[1].cause, Cause::Deliver(ticket));
}

/// What the door and the window show after typing through `typing` and adding.
fn typed_then_added(typing: Typing) -> Result<(), String> {
    use CollectionKind::{Open, Read};
    let (_dir, app) = compiled();
    let mut engine = mapped(&app);
    let mut port = port(&app);
    engine.open("/").map_err(|e| format!("{e:?}"))?;
    present(&mut engine);
    assert_eq!(serve(&mut engine, &mut port), [Open, Read]);
    // A title typed through the entry, then an add through the ordinary dispatch.
    assert_eq!(
        typing(&mut engine, "draft", "first".into()),
        Ok(Some(false))
    );
    let add = node(&mut engine, "add");
    assert_eq!(engine.post(Event::Press { node: add }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    present(&mut engine);
    let work = engine.take_collection_work();
    let edits: Vec<_> = (work.iter())
        .filter_map(|w| match &w.op {
            CollectionOp::Edit(edit) => Some(edit.writes.clone()),
            _ => None,
        })
        .collect();
    let title = records::Value::Text("first".into());
    let added = matches!(&edits[..], [writes] if matches!(&writes[..],
        [Write::Add(row)] if row.fields.get(1) == Some(&title)));
    if work.len() != 1 || !added {
        return Err(format!(
            "the typed title and the add are one edit: {edits:?}"
        ));
    }
    let answer = |port: &mut OriginInterim<'static>, op: &CollectionOp| match op {
        CollectionOp::Edit(edit) => CollectionReply::Edited(port.edit(edit.clone())),
        other => panic!("an edit, not {other:?}"),
    };
    for CollectionWork { capability, op } in work {
        let reply = answer(&mut port, &op);
        assert_eq!(
            engine.deliver_collection(&capability, reply),
            Verdict::Accepted
        );
    }
    present(&mut engine);
    let demanded: Vec<_> = (engine.take_collection_work().into_iter())
        .map(|w| w.op.kind())
        .collect();
    if demanded != [Read] {
        return Err(format!("the edit's answer demands one read: {demanded:?}"));
    }
    // A publication left due is run before the entry returns, as `run` runs it. No turn a
    // typing entry drains on this fixture leaves one due (an add, a named add, a turn
    // refused after its write, a refused edit), so the mark is set here.
    let due = |engine: &mut Collecting| engine.engine.selected_runner().unwrap().data().due;
    for typed in ["second", "third"] {
        engine.engine.selected_runner().unwrap().data().due = true;
        let turns = engine.next_turn_index();
        assert_eq!(typing(&mut engine, "draft", typed.into()), Ok(Some(false)));
        let published = engine.next_turn_index() - turns;
        if due(&mut engine) || published != 2 {
            return Err(format!(
                "the publication due is run before the entry returns: due {}, {published} turns",
                due(&mut engine)
            ));
        }
    }
    let draft = engine.interim().state(&["draft".into()]);
    assert_eq!(draft, Ok(vec!["\"third\"".into()]));
    Ok(())
}

#[test]
fn a_typed_title_and_an_add_reach_the_door_as_one_edit_and_its_read() {
    assert_eq!(typed_then_added(Collecting::type_from_host), Ok(()));
}

#[test]
fn an_entry_that_skips_the_publish_is_refused() {
    let refused = typed_then_added(unpublished).expect_err("the seed is refused");
    assert!(refused.contains("before the entry returns"), "{refused}");
}

#[path = "reply_tests.rs"]
mod reply_tests;
