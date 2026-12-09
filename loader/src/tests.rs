use super::*;
use exact_engine_api::*;
use faults::{Action, Faults, Row};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Seed {
    IgnoreForced,
    ServeStale,
    NoAbort,
    LateReply,
    StorePatch,
    NoBodyBound,
    LoseReleasedCancellation,
    RememberStored,
    LoseOversizedInvalidation,
    StoreOnlyDelivered,
}

#[derive(Default)]
pub(super) struct Stub {
    next: u64,
    pub(super) work: Vec<Work<CapabilityInfo>>,
    cancelled: Vec<Ticket>,
    pub(super) delivered: Vec<(Ticket, Reply)>,
    refusal: Option<Verdict>,
    holds_completions: bool,
}
impl Stub {
    pub(super) fn ask(&mut self, method: &str, forced: bool) {
        self.next += 1;
        self.work.push(Work {
            capability: CapabilityInfo {
                ticket: self.next,
                session: 1,
                generation: 1,
                owner: 1,
                kind: exact_model::Kind::OneShot,
            },
            target: "notes".into(),
            method: method.into(),
            url: "https://notes.example/a".into(),
            headers: vec![],
            body: vec![],
            forced,
        });
    }
}
impl Engine for Stub {
    type Capability = CapabilityInfo;
    fn info(c: &CapabilityInfo) -> CapabilityInfo {
        c.clone()
    }
    fn post(&mut self, _: Event) -> Verdict {
        Verdict::Queued
    }
    fn run(&mut self) -> Verdict {
        Verdict::Idle
    }
    fn sync(&mut self, _: Question) -> Result<Answered, Verdict> {
        Err(Verdict::Ended)
    }
    fn resize(&mut self, _: Viewport) -> Verdict {
        Verdict::Accepted
    }
    fn refuse(&mut self, _: exact_engine_api::Acknowledgement) -> Verdict {
        Verdict::Accepted
    }
    fn acknowledge(&mut self, _: Acknowledgement) -> Verdict {
        Verdict::Accepted
    }
    fn completions_held(&self) -> bool {
        self.holds_completions
    }
    fn deliver(&mut self, c: &CapabilityInfo, r: Reply) -> Verdict {
        self.delivered.push((c.ticket, r));
        self.refusal.unwrap_or(Verdict::Accepted)
    }
    fn take_work(&mut self) -> Vec<Work<CapabilityInfo>> {
        std::mem::take(&mut self.work)
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        std::mem::take(&mut self.cancelled)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        Ok(None)
    }
    fn open(&mut self, u: &str) -> Result<String, Refusal> {
        Ok(u.into())
    }
    fn url(&self) -> String {
        String::new()
    }
    fn turns(&self, _: u64) -> Vec<Turn> {
        vec![]
    }
}
#[derive(Default)]
struct Wire {
    started: Vec<(Exchange, Request)>,
    aborted: Vec<Exchange>,
}
impl Transport for Wire {
    fn start(&mut self, e: Exchange, r: &Request) {
        self.started.push((e, r.clone()));
    }
    fn abort(&mut self, e: &Exchange) {
        self.aborted.push(e.clone());
    }
}
fn answer(cc: &str, body: &str) -> Reply {
    Reply::Response {
        status: 200,
        headers: vec![("Cache-Control".into(), cc.into())],
        body: body.as_bytes().to_vec(),
    }
}
fn row(action: Action) -> Row {
    Row {
        prefix: "https://notes.example/".into(),
        method: None,
        action,
        after: 0,
        park: false,
        times: None,
    }
}
fn issue(
    l: &mut Loader<CapabilityInfo>,
    e: &mut Stub,
    w: &mut Wire,
    m: &str,
    forced: bool,
    now: Time,
) -> Exchange {
    e.ask(m, forced);
    l.pump(e, w, now);
    w.started
        .last()
        .expect("request starts an exchange")
        .0
        .clone()
}
fn warmed() -> (Loader<CapabilityInfo>, Stub, Wire) {
    let (mut l, mut e, mut w) = (Loader::new(32), Stub::default(), Wire::default());
    let x = issue(&mut l, &mut e, &mut w, "GET", false, 0);
    assert_eq!(
        l.complete(&x, answer("max-age=2", "old"), 0),
        Verdict::Queued
    );
    l.pump(&mut e, &mut w, 0);
    (l, e, w)
}
#[test]
fn notes_slice() {
    let app = notes_app();
    let plan = contract::compile_path(&app.join("app.contract")).unwrap();
    let make = || {
        exact_core_engine::CoreEngine::new(
            plan.clone(),
            1,
            exact_core_engine::HostInputs {
                viewport: Viewport {
                    width: 390.,
                    height: 844.,
                    font: 17.,
                },
                platform: Box::new(Mono),
                column: exact_kernel::style::metrics::column(),
            },
        )
        .unwrap()
    };
    let baseline = exact_engine_slice::run_delivered(&mut make(), &app).unwrap();
    let mut loaded = Loaded::new(make(), Faults::default(), 1024 * 1024);
    let got = exact_engine_slice::run_delivered(&mut loaded, &app).unwrap();
    compare_slice(got, baseline, false).unwrap();
    std::fs::remove_dir_all(app).unwrap();
}
fn compare_slice(
    got: exact_engine_slice::Report,
    baseline: exact_engine_slice::Report,
    seed: bool,
) -> Result<(), String> {
    if !seed && (!got.failures().is_empty() || !baseline.failures().is_empty()) {
        return Err(format!(
            "unexpected slice failure: loaded {:?}; interim {:?}",
            got.failures(),
            baseline.failures()
        ));
    }
    let observations = |r: exact_engine_slice::Report| {
        r.0.into_iter()
            .map(|o| (o.name, o.holds, o.failed))
            .collect::<Vec<_>>()
    };
    if observations(got) != observations(baseline) {
        return Err("slice observations differ".into());
    }
    Ok(())
}
fn refused(result: Result<(), String>, expected: &str) {
    let failure = result.expect_err("the acceptance path must refuse the seeded mutation");
    assert!(failure.contains(expected), "{failure}");
    println!("seed refused: {failure}");
}
fn cache_check(seed: &str) -> Result<(), String> {
    let (mut l, mut e, mut w) = warmed();
    l.state.seed = match seed {
        "forced" => Some(Seed::IgnoreForced),
        "stale" => Some(Seed::ServeStale),
        _ => None,
    };
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 1999);
    if w.started.len() != 1 || e.delivered.len() != 2 {
        return Err("fresh GET must reuse the stored answer".into());
    }
    if e.delivered[1].1 != answer("max-age=2", "old") {
        return Err("stored answer differs".into());
    }
    e.ask("GET", true);
    l.pump(&mut e, &mut w, 1999);
    if w.started.len() != 2 {
        return Err("forced GET must start a new exchange".into());
    }
    let x = w.started[1].0.clone();
    l.complete(&x, answer("max-age=2", "new"), 1999);
    l.pump(&mut e, &mut w, 1999);
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 2000);
    if e.delivered.last().unwrap().1 != answer("max-age=2", "new") {
        return Err("forced answer must replace the entry".into());
    }
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 3999);
    if w.started.len() != 3 {
        return Err("GET at max-age must start an exchange".into());
    }
    Ok(())
}
#[test]
fn cache_reuses_expires_and_forces() {
    cache_check("").unwrap();
}
#[test]
fn seeded_store_ignores_forced() {
    refused(cache_check("forced"), "forced GET");
}
#[test]
fn seeded_store_serves_stale() {
    refused(cache_check("stale"), "max-age");
}
fn cancellation_check(seed: &str) -> Result<(), String> {
    let (mut l, mut e, mut w) = (Loader::new(32), Stub::default(), Wire::default());
    l.state.seed = match seed {
        "abort" => Some(Seed::NoAbort),
        "late" => Some(Seed::LateReply),
        _ => None,
    };
    let x = issue(&mut l, &mut e, &mut w, "GET", false, 0);
    e.cancelled.push(1);
    l.pump(&mut e, &mut w, 0);
    e.cancelled.push(1);
    l.pump(&mut e, &mut w, 0);
    if w.aborted.len() != 1 {
        return Err("cancel must abort exactly once".into());
    }
    let v = l.complete(&x, answer("", "late"), 1);
    l.pump(&mut e, &mut w, 1);
    if v != Verdict::Cancelled || !e.delivered.is_empty() {
        return Err("late completion must not deliver".into());
    }
    Ok(())
}
#[test]
fn cancellation_aborts_once_and_refuses_late_completion() {
    cancellation_check("").unwrap();
}
#[test]
fn seeded_cancellation_does_not_abort() {
    refused(cancellation_check("abort"), "abort exactly once");
}
#[test]
fn seeded_late_completion_is_delivered() {
    refused(cancellation_check("late"), "must not deliver");
}
fn unsafe_check(seed: bool) -> Result<(), String> {
    let (mut l, mut e, mut w) = warmed();
    if seed {
        l.state.seed = Some(Seed::StorePatch);
    }
    let x = issue(&mut l, &mut e, &mut w, "PATCH", false, 1);
    l.complete(&x, answer("max-age=2", "patched"), 1);
    l.pump(&mut e, &mut w, 1);
    let before = w.started.len();
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 2);
    if w.started.len() != before + 1 {
        return Err("successful PATCH must invalidate, never populate GET storage".into());
    }
    let before = w.started.len();
    e.ask("PATCH", false);
    l.pump(&mut e, &mut w, 2);
    if w.started.len() != before + 1 {
        return Err("PATCH must never reuse storage".into());
    }
    Ok(())
}
#[test]
fn patch_is_not_stored_and_invalidates_get() {
    unsafe_check(false).unwrap();
}
#[test]
fn seeded_patch_is_stored() {
    assert!(unsafe_check(true).unwrap_err().contains("never populate"));
}
fn fault_check(seed: bool) -> Result<(), String> {
    for action in [
        Action::Answer(Reply::Response {
            status: 503,
            headers: vec![("Retry-After".into(), "2".into())],
            body: b"busy".to_vec(),
        }),
        Action::Unreachable,
        Action::Dropped {
            status: 200,
            headers: vec![("Content-Length".into(), "8".into())],
        },
    ] {
        let mut f = Faults::new(vec![row(action.clone())]).unwrap();
        let (mut l, mut e) = (Loader::new(32), Stub::default());
        e.ask("GET", false);
        l.pump(&mut e, &mut f, 0);
        f.wrong_answer = seed;
        let mut s = f.settle(0);
        if s.completed.len() != 1 {
            return Err("fault must complete one exchange".into());
        }
        let (_, ref mut reply) = s.completed[0];
        match (&action, reply) {
            (Action::Answer(want), got) if want == got => {}
            (
                Action::Unreachable,
                Reply::Failed {
                    kind: FailureKind::Network,
                    message,
                },
            ) if message.contains("unreachable") => {}
            (
                Action::Dropped { .. },
                Reply::Failed {
                    kind: FailureKind::Network,
                    message,
                },
            ) if message.contains("dropped after headers") => {}
            _ => return Err("fault must preserve its answer or named failure".into()),
        }
    }
    Ok(())
}
#[test]
fn status_unreachable_and_dropped() {
    fault_check(false).unwrap();
}
#[test]
fn seeded_fault_loses_its_answer() {
    refused(fault_check(true), "preserve its answer");
}
fn settle_check(seed: bool) -> Result<(), String> {
    let mut delayed = row(Action::Answer(answer("", "due")));
    delayed.after = 20;
    let mut parked = row(Action::Answer(answer("", "parked")));
    parked.prefix.push('a');
    parked.park = true;
    let mut f = Faults::new(vec![delayed, parked]).unwrap();
    let (mut l, mut e) = (Loader::new(32), Stub::default());
    f.clock(10);
    e.ask("GET", false);
    l.pump(&mut e, &mut f, 10);
    let x = f.take_started().pop().unwrap().capability;
    e.ask("GET", false);
    e.work[0].url = "https://notes.example/b".into();
    l.pump(&mut e, &mut f, 10);
    if !f.settle(29).completed.is_empty() {
        return Err("after uses the caller clock".into());
    }
    f.release_parked = seed;
    let s = f.settle(30);
    if s.completed.len() != 1 || s.parked.len() != 1 || s.parked[0].0 != 1 {
        return Err("settle must finish due answers and report the parked row".into());
    }
    if !f.settle(1000).completed.is_empty() {
        return Err("settle must not release parked answers".into());
    }
    if f.release(&x).unwrap().1 != answer("", "parked") {
        return Err("release must return parked answer".into());
    }
    Ok(())
}
#[test]
fn settle_uses_caller_clock_and_reports_parked() {
    settle_check(false).unwrap();
}
#[test]
fn seeded_settle_releases_parked() {
    refused(settle_check(true), "report the parked row");
}
#[test]
fn parked_answers_reorder_forced_is_distinct_and_drop_fails_all() {
    let mut r = row(Action::Answer(answer("", "parked")));
    r.park = true;
    let mut f = Faults::new(vec![r]).unwrap();
    let (mut l, mut e) = (Loader::new(32), Stub::default());
    e.ask("GET", false);
    e.ask("GET", true);
    l.pump(&mut e, &mut f, 0);
    let started = f.take_started();
    assert_eq!(started.len(), 2);
    let (a, b) = (&started[0].capability, &started[1].capability);
    let (x, r) = f.release(b).unwrap();
    l.complete(&x, r, 0);
    l.pump(&mut e, &mut f, 0);
    assert_eq!(e.delivered.iter().map(|r| r.0).collect::<Vec<_>>(), [2]);
    assert_eq!(f.settle(100).parked.len(), 1);
    let (x, r) = f.release(a).unwrap();
    l.complete(&x, r, 0);
    l.pump(&mut e, &mut f, 0);
    assert_eq!(e.delivered.iter().map(|r| r.0).collect::<Vec<_>>(), [2, 1]);
    e.ask("GET", false);
    l.pump(&mut e, &mut f, 0);
    let parked = f.take_started().pop().unwrap().capability;
    e.ask("GET", false);
    l.pump(&mut e, &mut f, 0);
    let other = f.take_started().pop().unwrap().capability;
    drop(l);
    for x in [&parked, &other] {
        assert!(
            matches!(x.failure(),Some(Reply::Failed {kind: FailureKind::Refused, message}) if message.contains("loader closed"))
        );
    }
}
fn body_check(seed: bool) -> Result<(), String> {
    let (mut l, mut e, mut w) = (Loader::new(3), Stub::default(), Wire::default());
    if seed {
        l.state.seed = Some(Seed::NoBodyBound);
    }
    let x = issue(&mut l, &mut e, &mut w, "GET", false, 0);
    l.complete(&x, answer("max-age=2", "four"), 0);
    l.pump(&mut e, &mut w, 0);
    match &e.delivered[0].1 {
        Reply::Failed {
            kind: FailureKind::Refused,
            message,
        } if message.contains("body-ceiling") && message.contains('3') && message.contains('4') => {
            Ok(())
        }
        _ => Err("body-ceiling must name bound 3 and measured 4".into()),
    }
}
#[test]
fn body_ceiling_names_bound_and_measured_size() {
    body_check(false).unwrap();
}
#[test]
fn seeded_body_ceiling_checks_nothing() {
    refused(body_check(true), "body-ceiling");
}

#[test]
fn batched_completions_keep_arrival_order_and_duplicates_are_consumed() {
    let (mut l, mut e, mut w) = (Loader::new(32), Stub::default(), Wire::default());
    let a = issue(&mut l, &mut e, &mut w, "GET", false, 0);
    let b = issue(&mut l, &mut e, &mut w, "GET", true, 0);
    assert_eq!(l.complete(&b, answer("", "second"), 0), Verdict::Queued);
    assert_eq!(
        l.complete(&b, answer("", "duplicate"), 0),
        Verdict::Consumed
    );
    assert_eq!(l.complete(&a, answer("", "first"), 0), Verdict::Queued);
    l.pump(&mut e, &mut w, 0);
    assert_eq!(e.delivered.iter().map(|r| r.0).collect::<Vec<_>>(), [2, 1]);
    assert_eq!(
        l.complete(&b, answer("", "duplicate"), 0),
        Verdict::Consumed
    );
    l.pump(&mut e, &mut w, 100);
    assert_eq!((w.started.len(), e.delivered.len()), (2, 2));
}
#[test]
fn cancellation_before_pump_discards_delivery_but_keeps_the_server_answer() {
    let (mut l, mut e, mut w) = (Loader::new(32), Stub::default(), Wire::default());
    let x = issue(&mut l, &mut e, &mut w, "GET", false, 0);
    l.complete(&x, answer("max-age=2", "late"), 0);
    e.cancelled.push(1);
    l.pump(&mut e, &mut w, 0);
    assert_eq!(w.aborted.len(), 1);
    assert!(e.delivered.is_empty());
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 1);
    assert_eq!(
        w.started.len(),
        1,
        "complete server answer must populate storage despite cancellation"
    );
    assert_eq!(e.delivered.last().unwrap().1, answer("max-age=2", "late"));
}
#[test]
fn no_store_replaces_a_stored_answer_and_body_at_bound_is_allowed() {
    let (mut l, mut e, mut w) = warmed();
    let x = issue(&mut l, &mut e, &mut w, "GET", true, 1);
    l.complete(&x, answer("max-age=10, no-store", "new"), 1);
    l.pump(&mut e, &mut w, 1);
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 2);
    assert_eq!(w.started.len(), 3);
    let x = w.started.last().unwrap().0.clone();
    let exact = "x".repeat(32);
    l.complete(&x, answer("", &exact), 2);
    l.pump(&mut e, &mut w, 2);
    assert_eq!(e.delivered.last().unwrap().1, answer("", &exact));
}
#[test]
fn header_partitions_and_bad_freshness_never_reuse() {
    for cc in [
        "max-age=0",
        "max-age=bad",
        "max-age=1, max-age=2",
        "max-age=2, no-cache",
    ] {
        let (mut l, mut e, mut w) = (Loader::new(32), Stub::default(), Wire::default());
        let x = issue(&mut l, &mut e, &mut w, "GET", false, 0);
        l.complete(&x, answer(cc, "a"), 0);
        l.pump(&mut e, &mut w, 0);
        e.ask("GET", false);
        l.pump(&mut e, &mut w, 0);
        assert_eq!(w.started.len(), 2, "{cc}");
    }
    let (mut l, mut e, mut w) = warmed();
    e.ask("GET", false);
    e.work[0]
        .headers
        .push(("Authorization".into(), "another".into()));
    l.pump(&mut e, &mut w, 1);
    assert_eq!(w.started.len(), 2);
}
#[test]
fn foreign_tokens_are_refused_and_teardown_settles_parked_as_failure() {
    let mut r = row(Action::Unreachable);
    r.park = true;
    let mut f = Faults::new(vec![r]).unwrap();
    let (mut l, mut e) = (Loader::new(32), Stub::default());
    e.ask("GET", false);
    l.pump(&mut e, &mut f, 0);
    let x = f.take_started().pop().unwrap().capability;
    let mut other: Loader<CapabilityInfo> = Loader::new(32);
    assert_eq!(
        other.complete(&x, answer("", "foreign"), 0),
        Verdict::WrongSession
    );
    drop(l);
    let settled = f.settle(0);
    assert_eq!(settled.completed.len(), 1);
    assert!(settled.parked.is_empty());
    assert!(
        matches!(&settled.completed[0].1,Reply::Failed {message, ..} if message.contains("loader closed"))
    );
    assert!(e.delivered.is_empty());
}
#[test]
fn invalid_fault_rows_are_refused_with_the_fix() {
    let mut r = row(Action::Unreachable);
    r.times = Some(0);
    assert!(Faults::new(vec![r])
        .err()
        .unwrap()
        .contains("positive count"));
    let mut r = row(Action::Unreachable);
    r.prefix.clear();
    assert!(Faults::new(vec![r]).err().unwrap().contains("URL prefix"));
}
#[test]
fn loaded_settle_delivers_due_fault_answers_through_the_loader() {
    let mut r = row(Action::Answer(answer("", "due")));
    r.after = 10;
    let mut e = Stub::default();
    e.ask("GET", false);
    let mut loaded = Loaded::new(e, Faults::new(vec![r]).unwrap(), 32);
    assert_eq!(loaded.take_work().len(), 1);
    loaded.settle(9);
    assert!(loaded.engine.delivered.is_empty());
    loaded.settle(10);
    assert_eq!(loaded.engine.delivered.len(), 1);
}

fn released_cancellation_check(seed: bool) -> Result<(), String> {
    let (mut l, mut e, mut w) = (Loader::new(32), Stub::default(), Wire::default());
    let a = issue(&mut l, &mut e, &mut w, "GET", false, 0);
    l.complete(&a, answer("", "ready"), 0);
    e.ask("GET", false);
    e.cancelled = vec![1, 2];
    l.state.seed = seed.then_some(Seed::LoseReleasedCancellation);
    l.pump(&mut e, &mut w, 0);
    for (x, _) in w.started.clone() {
        l.complete(&x, answer("", "late"), 1);
    }
    l.pump(&mut e, &mut w, 1);
    if w.started.len() != 1 || !e.delivered.is_empty() || w.aborted.len() != 1 {
        return Err("cancelled released work must neither start nor deliver".into());
    }
    Ok(())
}
#[test]
fn cancellation_survives_a_removed_ready_flight() {
    released_cancellation_check(false).unwrap();
}
#[test]
fn seeded_cancellation_is_lost_before_released_work() {
    refused(
        released_cancellation_check(true),
        "neither start nor deliver",
    );
}
fn stored_replay_check(seed: bool) -> Result<(), String> {
    let (mut l, mut e, mut w) = warmed();
    e.ask("GET", true);
    e.work[0].url = "https://notes.example/b".into();
    l.pump(&mut e, &mut w, 1);
    let unrelated = w.started.last().unwrap().0.clone();
    let patch = issue(&mut l, &mut e, &mut w, "PATCH", false, 1);
    l.complete(&unrelated, answer("", "other"), 1);
    l.complete(&patch, answer("", "changed"), 1);
    e.ask("GET", false);
    l.state.seed = seed.then_some(Seed::RememberStored);
    l.pump(&mut e, &mut w, 1);
    let before = w.started.len();
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 2);
    if w.started.len() != before + 1 {
        return Err("stored delivery must not reinstall an invalidated answer".into());
    }
    Ok(())
}
#[test]
fn stored_delivery_never_repopulates_an_invalidated_entry() {
    stored_replay_check(false).unwrap();
}
#[test]
fn seeded_stored_delivery_reinstalls_an_old_answer() {
    refused(stored_replay_check(true), "must not reinstall");
}
fn oversized_mutation_check(seed: bool) -> Result<(), String> {
    let (mut l, mut e, mut w) = warmed();
    let patch = issue(&mut l, &mut e, &mut w, "PATCH", false, 1);
    l.state.seed = seed.then_some(Seed::LoseOversizedInvalidation);
    l.complete(&patch, answer("max-age=2", &"x".repeat(33)), 1);
    l.pump(&mut e, &mut w, 1);
    if !matches!(&e.delivered.last().unwrap().1, Reply::Failed { message, .. }
        if message.contains("body-ceiling") && message.contains("33") && message.contains("32"))
    {
        return Err("oversized mutation must deliver its named body-ceiling failure".into());
    }
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 2);
    if w.started.len() != 3 {
        return Err("oversized successful mutation must invalidate".into());
    }
    Ok(())
}
#[test]
fn oversized_successful_mutation_invalidates_and_delivers_failure() {
    oversized_mutation_check(false).unwrap();
}
#[test]
fn seeded_oversized_mutation_loses_invalidation() {
    refused(oversized_mutation_check(true), "must invalidate");
}
fn holding_report(failed: bool) -> exact_engine_slice::Report {
    exact_engine_slice::Report(vec![exact_engine_slice::Outcome {
        name: "holding step".into(),
        awaits: String::new(),
        holds: true,
        fails: String::new(),
        failed: if failed {
            vec![("writes".into(), "missing".into())]
        } else {
            vec![]
        },
    }])
}
fn slice_failure_check(seed: bool) -> Result<(), String> {
    compare_slice(holding_report(false), holding_report(false), seed)?;
    for (got, baseline) in [(true, true), (true, false), (false, true)] {
        let err = compare_slice(holding_report(got), holding_report(baseline), seed)
            .err()
            .unwrap_or_default();
        if !err.contains("unexpected slice failure") {
            return Err("slice comparison must refuse every unexpected failure".into());
        }
    }
    Ok(())
}
#[test]
fn slice_comparison_refuses_unexpected_failures_on_either_side() {
    slice_failure_check(false).unwrap();
}
#[test]
fn seeded_slice_comparison_accepts_shared_failure() {
    refused(slice_failure_check(true), "refuse every unexpected failure");
}
fn server_store_check(seed: bool, method: &str, door: Verdict) -> Result<(), String> {
    let (mut l, mut e, mut w) = warmed();
    l.state.seed = seed.then_some(Seed::StoreOnlyDelivered);
    e.refusal = Some(door);
    let x = issue(&mut l, &mut e, &mut w, method, true, 1);
    l.complete(&x, answer("max-age=2", "changed"), 1);
    if l.pump(&mut e, &mut w, 1)[0].1 != door {
        return Err("door must refuse the completion".into());
    }
    e.ask("GET", false);
    l.pump(&mut e, &mut w, 2);
    if method == "GET"
        && (w.started.len() != 2 || e.delivered.last().unwrap().1 != answer("max-age=2", "changed"))
    {
        return Err("server answer must be stored despite the door's refusal".into());
    }
    if method == "PATCH" && w.started.len() != 3 {
        return Err("server mutation must invalidate despite the door's refusal".into());
    }
    Ok(())
}
#[test]
fn storage_follows_server_answers_despite_door_refusal() {
    for method in ["GET", "PATCH"] {
        for verdict in [Verdict::Cancelled, Verdict::CommitRefused] {
            server_store_check(false, method, verdict).unwrap();
        }
    }
}

#[test]
fn a_get_served_during_suspension_reads_the_held_response() {
    let (mut loader, mut engine, mut wire) = warmed();
    let forced = issue(&mut loader, &mut engine, &mut wire, "GET", true, 1);
    let response = answer("max-age=2", "changed");
    assert_eq!(
        loader.complete(&forced, response.clone(), 1),
        Verdict::Queued
    );
    engine.holds_completions = true;
    assert_eq!(
        loader.pump(&mut engine, &mut wire, 1)[0].1,
        Verdict::Suspended
    );
    engine.ask("GET", false);
    assert_eq!(loader.pump(&mut engine, &mut wire, 2).len(), 2);
    assert_eq!(engine.delivered.len(), 1);
    assert_eq!(wire.started.len(), 2);
    engine.holds_completions = false;
    assert_eq!(loader.pump(&mut engine, &mut wire, 2).len(), 2);
    assert_eq!(engine.delivered[1].1, response);
    assert_eq!(engine.delivered[2].1, response);
    engine.ask("GET", false);
    loader.pump(&mut engine, &mut wire, 3);
    assert_eq!(engine.delivered.last().unwrap().1, response);
    assert_eq!(wire.started.len(), 2);
}

#[test]
fn a_get_released_beside_a_newer_answer_reads_the_newer_one() {
    let (mut loader, mut engine, mut wire) = warmed();
    let first = issue(&mut loader, &mut engine, &mut wire, "GET", true, 1);
    engine.holds_completions = true;
    assert_eq!(
        loader.complete(&first, answer("max-age=9", "older"), 1),
        Verdict::Queued
    );
    assert_eq!(
        loader.pump(&mut engine, &mut wire, 1)[0].1,
        Verdict::Suspended
    );
    let second = issue(&mut loader, &mut engine, &mut wire, "GET", true, 1);
    let newer = answer("max-age=9", "newer");
    assert_eq!(loader.complete(&second, newer.clone(), 1), Verdict::Queued);
    // The newer answer and an unforced read reach the same drive behind the held one.
    engine.ask("GET", false);
    loader.pump(&mut engine, &mut wire, 1);
    let started = wire.started.len();
    engine.holds_completions = false;
    loader.pump(&mut engine, &mut wire, 1);
    assert_eq!(engine.delivered.last().unwrap().1, newer);
    assert_eq!(wire.started.len(), started);
}

#[test]
fn held_responses_update_storage_once_even_when_an_exchange_is_cancelled() {
    for method in ["GET", "PATCH"] {
        let (mut loader, mut engine, mut wire) = warmed();
        let held = issue(&mut loader, &mut engine, &mut wire, method, true, 1);
        engine.holds_completions = true;
        assert_eq!(
            loader.complete(&held, answer("max-age=2", "changed"), 1),
            Verdict::Queued
        );
        assert_eq!(
            loader.pump(&mut engine, &mut wire, 1)[0].1,
            Verdict::Suspended
        );

        // A mutation must send this read to the server. Force the read after a GET
        // so a later server answer replaces the first held answer in storage.
        engine.ask("GET", method == "GET");
        loader.pump(&mut engine, &mut wire, 2);
        assert_eq!(
            wire.started.len(),
            3,
            "{method} must release a network read"
        );
        let read = &wire.started[2].0;
        let ticket = read.info().ticket;
        let newest = answer("max-age=2", "newest");
        assert_eq!(loader.complete(read, newest.clone(), 2), Verdict::Queued);
        assert_eq!(loader.pump(&mut engine, &mut wire, 2).len(), 2);
        engine.cancelled.push(ticket);

        engine.ask("GET", false);
        loader.pump(&mut engine, &mut wire, 3);
        assert_eq!(wire.aborted.len(), 1);
        assert_eq!(wire.started.len(), 3);
        engine.holds_completions = false;
        assert_eq!(loader.pump(&mut engine, &mut wire, 3).len(), 2);
        assert_eq!(engine.delivered[2].1, newest, "{method} while held");

        engine.ask("GET", false);
        loader.pump(&mut engine, &mut wire, 4);
        assert_eq!(wire.started.len(), 3);
        assert_eq!(
            engine.delivered.last().unwrap().1,
            newest,
            "{method} after resume"
        );
    }
}

#[test]
fn terminal_verdicts_end_held_exchanges() {
    for verdict in [
        Verdict::OwnerGone,
        Verdict::Cancelled,
        Verdict::StaleGeneration,
        Verdict::Consumed,
    ] {
        let (mut loader, mut engine, mut wire) =
            (Loader::new(32), Stub::default(), Wire::default());
        let exchange = issue(&mut loader, &mut engine, &mut wire, "GET", false, 0);
        let response = answer("", "held");
        assert_eq!(
            loader.complete(&exchange, response.clone(), 0),
            Verdict::Queued
        );
        engine.holds_completions = true;
        assert_eq!(
            loader.pump(&mut engine, &mut wire, 0)[0].1,
            Verdict::Suspended
        );
        engine.holds_completions = false;
        engine.refusal = Some(verdict);
        assert_eq!(loader.pump(&mut engine, &mut wire, 1)[0].1, verdict);
        assert_eq!(loader.complete(&exchange, response, 2), Verdict::Consumed);
        assert!(loader.pump(&mut engine, &mut wire, 2).is_empty());
    }
}

#[test]
fn a_later_transport_pass_reports_only_newly_held_replies() {
    let reports = |forget_first_pass| {
        let (mut loader, mut engine, mut wire) =
            (Loader::new(32), Stub::default(), Wire::default());
        let first = issue(&mut loader, &mut engine, &mut wire, "GET", true, 0);
        let second = issue(&mut loader, &mut engine, &mut wire, "GET", true, 0);
        engine.holds_completions = true;
        let mut already_reported = 0;
        let mut transport_pass = |exchange: &Exchange, already_reported: &mut usize| {
            assert_eq!(
                loader.complete(exchange, answer("", "ready"), 0),
                Verdict::Queued
            );
            loader
                .state
                .pump_ready(&mut engine, &mut wire, 0, already_reported)
                .into_iter()
                .map(|(exchange, verdict)| {
                    assert_eq!(verdict, Verdict::Suspended);
                    exchange.info().ticket
                })
                .collect::<Vec<_>>()
        };
        let first_reports = transport_pass(&first, &mut already_reported);
        if forget_first_pass {
            already_reported = 0;
        }
        let second_reports = transport_pass(&second, &mut already_reported);
        assert!(engine.delivered.is_empty());
        [first_reports, second_reports]
    };
    let expected = [vec![1], vec![2]];
    assert_eq!(reports(false), expected);
    let repeated = reports(true);
    assert_eq!(repeated, [vec![1], vec![1, 2]]);
    assert_ne!(repeated, expected);
}

#[test]
fn unannounced_suspension_ends_the_exchange() {
    use std::panic::{catch_unwind, AssertUnwindSafe};

    let (mut loader, mut engine, mut wire) = (Loader::new(32), Stub::default(), Wire::default());
    let exchange = issue(&mut loader, &mut engine, &mut wire, "GET", false, 0);
    assert_eq!(
        loader.complete(&exchange, answer("", "ready"), 0),
        Verdict::Queued
    );
    engine.refusal = Some(Verdict::Suspended);
    let offered = catch_unwind(AssertUnwindSafe(|| loader.pump(&mut engine, &mut wire, 0)));
    match offered {
        Ok(outcomes) => assert_eq!(outcomes[0].1, Verdict::Suspended),
        Err(panic) => assert!(panic
            .downcast_ref::<String>()
            .unwrap()
            .contains("receiver failed to announce suspension")),
    }
    assert_eq!(
        loader.complete(&exchange, answer("", "later"), 1),
        Verdict::Consumed
    );
    assert!(loader.pump(&mut engine, &mut wire, 1).is_empty());
    assert_eq!(engine.delivered.len(), 1);
}

#[test]
fn seeded_storage_waits_for_delivery() {
    for method in ["GET", "PATCH"] {
        server_store_check(true, method, Verdict::CommitRefused).unwrap();
        refused(
            server_store_check(true, method, Verdict::Cancelled),
            "despite the door's refusal",
        );
    }
}

fn typed_failures(seed: bool) {
    use exact_core_engine::{CoreEngine, HostInputs};
    use exact_kernel::Kernel;
    use exact_runner::{DataError, DataSource, FailureKind as RawKind, Outcome, Runner, Value};
    struct Declared;
    impl DataSource for Declared {
        fn query(&mut self, name: &str, _: &[Value]) -> Result<Value, DataError> {
            Err(DataError::UnknownSource(name.into()))
        }
    }
    let source = "shape Item\n  value: string\nsource read() as shape Item\n  url \"https://notes.example/item\"\ncomponent App\n  resource item = read() as shape Item else empty()\n  derive error = match failure(item) { case some(f) => f.code, case none => \"\" }\n  view\n    text error testId=\"error\"\n";
    let plan = contract::compile(source).unwrap();
    let rows = [
        (
            exact_engine_api::FailureKind::Network,
            RawKind::Network,
            "offline",
        ),
        (
            exact_engine_api::FailureKind::Timeout,
            RawKind::Timeout,
            "timeout",
        ),
        (
            exact_engine_api::FailureKind::Refused,
            RawKind::Refused,
            "refused",
        ),
        (
            exact_engine_api::FailureKind::Status,
            RawKind::Unsupported,
            "error",
        ),
        (
            exact_engine_api::FailureKind::Decode,
            RawKind::Unsupported,
            "error",
        ),
    ];
    for (kind, raw, code) in rows {
        let reply = Reply::Failed {
            kind,
            message: "fixture fault".into(),
        };
        let fault = Row {
            prefix: "https://notes.example/".into(),
            method: None,
            action: Action::Answer(reply.clone()),
            after: 0,
            park: false,
            times: None,
        };
        let (mut l, mut faults) = (Loader::new(1024), Faults::new(vec![fault]).unwrap());
        let mut e = CoreEngine::new(
            plan.clone(),
            7,
            HostInputs {
                viewport: Viewport {
                    width: 390.,
                    height: 844.,
                    font: 17.,
                },
                platform: Box::new(Fixed),
                column: exact_kernel::style::metrics::column(),
            },
        )
        .unwrap();
        e.open("/").unwrap();
        l.pump(&mut e, &mut faults, 0);
        let settled = faults.settle(0);
        let [(x, got)] = settled.completed.as_slice() else {
            panic!("one fault");
        };
        assert_eq!(got, &reply);
        let got = if seed {
            Reply::Failed {
                kind: exact_engine_api::FailureKind::Network,
                message: "fixture fault".into(),
            }
        } else {
            got.clone()
        };
        assert_eq!(l.complete(x, got, 0), Verdict::Queued);
        assert_eq!(l.pump(&mut e, &mut faults, 0)[0].1, Verdict::Accepted);
        let mut oracle = Runner::boot(
            plan.clone(),
            Declared,
            Kernel::with_monospace(),
            exact_runner::Viewport::default(),
            "/",
        )
        .unwrap();
        let request = oracle.take_requests().remove(0);
        let fault = match kind {
            FailureKind::Status => Outcome::Response(exact_runner::Response {
                status: 503,
                headers: vec![],
                body: vec![],
            }),
            FailureKind::Decode => Outcome::Response(exact_runner::Response {
                status: 200,
                headers: vec![],
                body: b"not JSON".to_vec(),
            }),
            _ => Outcome::Failed {
                kind: raw,
                message: "fixture fault".into(),
            },
        };
        oracle.fulfill(request.ticket, fault).unwrap();
        oracle.land_then();
        let expected = oracle.derive("error").unwrap();
        assert_eq!(expected, &exact_runner::Value::str(code));
        let Answered::Node(Some(node)) = e
            .sync(Question::Find {
                test_id: "error".into(),
            })
            .unwrap()
        else {
            panic!("error label");
        };
        assert_eq!(
            e.sync(Question::Text { node }),
            Ok(Answered::Texts(vec![code.into()]))
        );
    }
}
struct Fixed;
impl exact_engine_api::StyledPlatform for Fixed {
    fn measure(&self, r: &exact_engine_api::Measurement<'_>) -> exact_engine_api::Metrics {
        let size = r.runs[0].style.font_size;
        exact_engine_api::Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}
struct Mono;
impl exact_engine_api::StyledPlatform for Mono {
    fn measure(&self, r: &exact_engine_api::Measurement<'_>) -> exact_engine_api::Metrics {
        use exact_kernel::{
            AxisOffer, FromStyleRows as _, TextMeasureRequest, TextMeasurer, TextRun, TextStyle,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r.runs[0].style.font_size;
        let runs = [TextRun::new(
            &text,
            TextStyle {
                font_size: size,
                ..TextStyle::from_style(&Default::default())
            },
        )];
        let m = exact_kernel::MonospaceMeasurer::default().measure(&TextMeasureRequest {
            runs: &runs,
            paragraph: exact_kernel::text::Paragraph::from_style(&Default::default()),
            width: r.width,
            height: AxisOffer::MaxContent,
            exclusions: &[],
            atoms: Default::default(),
        });
        exact_engine_api::Metrics::new(m.width, m.height, m.first_baseline.unwrap_or(0.))
    }
}
#[test]
fn fault_kinds_reach_the_app_as_the_copied_runner_classifies_them() {
    typed_failures(false);
}
#[test]
fn seeded_fault_kinds_are_flattened() {
    assert!(std::panic::catch_unwind(|| typed_failures(true)).is_err());
}

// The slice edits Forma on disk, so even an interrupted run owns only this copy.
fn notes_app() -> std::path::PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes");
    let app = std::env::temp_dir().join(format!(
        "exact-loader-notes-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap_or("slice")
    ));
    std::fs::create_dir_all(app.join("data")).unwrap();
    for name in ["app.contract", "app.forma", "slice.toml"] {
        std::fs::copy(source.join(name), app.join(name)).unwrap();
    }
    for entry in std::fs::read_dir(source.join("data")).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), app.join("data").join(entry.file_name())).unwrap();
    }
    app
}

#[test]
fn seeded_interrupted_notes_edit_preserves_the_repository() {
    const SEED: &str = "EXACT_LOADER_INTERRUPTED_EDIT";
    if let Some(marker) = std::env::var_os(SEED) {
        let app = notes_app();
        let plan = contract::compile_path(&app.join("app.contract")).unwrap();
        let mut engine = exact_core_engine::CoreEngine::new(
            plan,
            1,
            exact_core_engine::HostInputs {
                viewport: Viewport {
                    width: 390.,
                    height: 844.,
                    font: 17.,
                },
                platform: Box::new(Mono),
                column: exact_kernel::style::metrics::column(),
            },
        )
        .unwrap();
        engine.open("/").unwrap();
        let forma = app.join("app.forma");
        let mut contents = std::fs::read_to_string(&forma).unwrap();
        contents.push_str("\n// note.ink = #b91c1c\n");
        std::fs::write(&forma, contents).unwrap();
        assert!(std::fs::read_to_string(&forma).unwrap().contains("#b91c1c"));
        let pending = Path::new(&marker).with_extension("pending");
        std::fs::write(&pending, app.to_str().unwrap()).unwrap();
        std::fs::rename(pending, marker).unwrap();
        loop {
            std::thread::park();
        }
    }
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes/app.forma");
    let before = std::fs::read(&source).unwrap();
    let sidecar = source.with_extension("forma.edit");
    assert!(!sidecar.exists());
    let marker = std::env::temp_dir().join(format!("exact-loader-edit-{}", std::process::id()));
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::seeded_interrupted_notes_edit_preserves_the_repository",
            "--nocapture",
        ])
        .env(SEED, &marker)
        .spawn()
        .unwrap();
    let pid = child.id();
    let start = std::time::Instant::now();
    while !marker.exists() && start.elapsed().as_secs() < 10 {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let ready = marker.exists();
    if child.try_wait().unwrap().is_none() {
        child.kill().unwrap();
    }
    let status = child.wait().unwrap();
    assert!(ready, "child {pid} never reached the edited copy: {status}");
    assert!(!status.success(), "child {pid} must be interrupted");
    assert_eq!(std::fs::read(&source).unwrap(), before);
    assert!(!sidecar.exists());
    let app = std::fs::read_to_string(&marker).unwrap();
    std::fs::remove_dir_all(app).unwrap();
    std::fs::remove_file(marker).unwrap();
    println!(
        "interrupted child {pid} after its Forma edit; repository bytes and sidecar unchanged"
    );
}
