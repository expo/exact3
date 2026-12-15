//! Run an authored hostless test against an isolated session.
use crate::api::{Answer, Op};
use crate::client::Client;
use crate::test_faults::Faults;
use crate::{Carrying, Hosts, Started};
use contract_syntax::{LayoutOperand, StateComparison, Step, TapForm, TestDecl};
use exact_engine_api::{Answered, Event, Question, Verdict};
use std::path::{Path, PathBuf};

pub use crate::origin::observed::start_observed_module_collection;
pub use crate::test_faults::{Failure, Hit};

/// The source records kept by the hostless test session.
#[derive(Clone, Copy)]
pub enum CompileMode {
    Development,
    Authored,
    Verification,
}

impl CompileMode {
    pub(crate) fn compiled(self, app: &Path) -> Result<exact_core_engine::Compiled, String> {
        self.compiled_with_refusal(app, |error| error.to_string())
    }

    pub(crate) fn compiled_with_refusal(
        self,
        app: &Path,
        refuse: impl FnOnce(contract::CompileError) -> String,
    ) -> Result<exact_core_engine::Compiled, String> {
        use exact_core_engine::Compiled;
        let entry = entry(app);
        match self {
            Self::Development | Self::Authored => Compiled::with_refusal(&entry, refuse),
            Self::Verification => Compiled::verification_with_refusal(&entry, refuse),
        }
    }

    /// Start a source-backed engine with this mode's development records.
    pub fn engine(self, app: &Path) -> Result<exact_core_engine::CoreEngine, String> {
        self.start(&self.compiled(app)?, crate::identity(app))
    }

    pub(crate) fn start(
        self,
        app: &exact_core_engine::Compiled,
        session: u64,
    ) -> Result<exact_core_engine::CoreEngine, String> {
        if matches!(self, Self::Authored) {
            exact_core_engine::CoreEngine::compiled_for_test(app, session, false)
        } else {
            exact_core_engine::CoreEngine::compiled(app, session)
        }
    }
}

/// The Contract file a session for `app` compiles: the app directory's
/// `app.contract`, or the component file `exact test` runs standalone (LLP
/// 1191 S4b), which the session is given in place of a directory.
pub(crate) fn entry(app: &Path) -> std::path::PathBuf {
    match app.is_file() {
        true => app.to_path_buf(),
        false => app.join("app.contract"),
    }
}

/// A component `root` tested standalone has no app directory, so no data
/// module to answer the app's own sources: one that asks any is refused.
pub(crate) fn standalone(root: &str, engine: &exact_core_engine::CoreEngine) -> Result<(), String> {
    let asked = engine.own_app_sources();
    if asked.is_empty() {
        return Ok(());
    }
    let asked = asked.iter().map(|s| format!("`{s}`")).collect::<Vec<_>>();
    Err(format!(
        "`{root}` asks {}, which only an app's data module answers, and a component tested standalone has no app: give each source a `url`, or test `{root}` through the app's tests",
        asked.join(", ")
    ))
}

/// Start an isolated replay with the development records selected by its compile mode.
pub fn start_replay(
    dir: &Path,
    app: &Path,
    carrying: Carrying,
    mode: CompileMode,
) -> Result<Started, String> {
    let options = (Hosts::default(), None, None, None, mode);
    crate::start_chosen(dir, app, options, carrying, crate::app_calls)
}

pub fn parse(app: &Path, source: &str, mode: CompileMode) -> Result<Vec<TestDecl>, String> {
    let tests = contract::tests(source).map_err(|error| error.to_string())?;
    if tests
        .iter()
        .flat_map(|test| &test.steps)
        .any(|s| matches!(s, Step::FailCall { .. }))
    {
        let declared = mode.engine(app)?.own_app_sources();
        for step in tests.iter().flat_map(|test| &test.steps) {
            if let Step::FailCall { source, span, .. } = step {
                if !declared.contains(source) {
                    let allowed = if declared.is_empty() {
                        "none".into()
                    } else {
                        declared.join(", ")
                    };
                    return Err(format!(
                        "{span}: fail call names undeclared app source {source:?}; declared app sources: {allowed}"
                    ));
                }
            }
        }
    }
    Ok(tests)
}

#[derive(Debug, Default)]
pub struct TestResult {
    pub assertions: Vec<String>,
    pub failures: Vec<String>,
    pub hits: Vec<Hit>,
    pub carrier_asks: usize,
}

pub fn run<T>(
    app: &Path,
    carrying: Carrying,
    test: &TestDecl,
    mode: CompileMode,
    read: impl FnOnce(&mut Client, TestResult) -> Result<T, String>,
) -> Result<(T, Vec<String>), String> {
    run_case(app, carrying, test, mode, None, read)
}

pub(crate) fn run_case<T>(
    app: &Path,
    carrying: Carrying,
    test: &TestDecl,
    mode: CompileMode,
    suite: Option<&crate::startup::SuitePlan>,
    read: impl FnOnce(&mut Client, TestResult) -> Result<T, String>,
) -> Result<(T, Vec<String>), String> {
    if !test.hosts.is_empty() {
        return Err(format!(
            "{:?} names hosts; exact test drives a hostless session",
            test.name
        ));
    }
    let dir = Dir::fresh()?;
    let faults = Faults::default();
    let started = crate::start_chosen(
        &dir.0,
        app,
        (Hosts::default(), suite, Some(faults.clone()), None, mode),
        carrying,
        crate::app_calls,
    )?;
    let Started::New(handle) = started else {
        return Err("a session already answered at a fresh test directory".into());
    };
    let result = (|| {
        let mut client = Client::connect(&dir.0).map_err(|error| error.to_string())?;
        let result = drive(&mut client, test, faults, app);
        read(&mut client, result)
    })();
    let closing = crate::close(&dir.0).map_err(|refusal| refusal.message);
    if closing.is_ok() {
        handle.join();
    }
    crate::after_close(result, closing)
}

fn authored_test_ids(app: &Path) -> Vec<String> {
    let Ok(sources) = crate::authored::Sources::read(app) else {
        return Vec::new();
    };
    let mut ids = std::collections::BTreeSet::new();
    for (_, _, text) in sources.contracts() {
        let Some(parsed) = text.and_then(|text| contract_syntax::parse(text).ok()) else {
            continue;
        };
        for (_, attr) in crate::authored::test_ids(&parsed) {
            if let contract_syntax::Expr::Str(s, _) = &attr.value {
                ids.insert(s.clone());
            }
        }
    }
    ids.into_iter().collect()
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0; b.len() + 1];
    for (i, ca) in a.chars().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

fn did_you_mean(target: &str, known: &[String]) -> String {
    if let Some(id) = known
        .iter()
        .find(|id| *id != target && id.eq_ignore_ascii_case(target))
    {
        return format!(" (did you mean {id:?}?)");
    }
    let lower = target.to_ascii_lowercase();
    let limit = (target.chars().count() / 3).max(2);
    known
        .iter()
        .filter_map(|id| {
            let d = edit_distance(&lower, &id.to_ascii_lowercase());
            (d <= limit).then_some((d, id))
        })
        .min_by_key(|(d, _)| *d)
        .map(|(_, id)| format!(" (did you mean {id:?}?)"))
        .unwrap_or_default()
}

fn drive(client: &mut Client, test: &TestDecl, faults: Faults, app: &Path) -> TestResult {
    let mut assertions = Vec::new();
    let refused = run_lines(client, test, &faults, app, &mut assertions).err();
    let mut table = faults.lock();
    let mut failures = table.unmet();
    failures.append(&mut table.errors);
    failures.extend(refused);
    TestResult {
        assertions,
        failures,
        hits: std::mem::take(&mut table.hits),
        carrier_asks: table.carrier_asks,
    }
}
fn take_work_requests(
    client: &mut Client,
    faults: &Faults,
    observed_hits: &mut usize,
) -> Result<Vec<(String, String, Vec<u8>)>, String> {
    let Answer::Work(work) = call(client, Op::TakeWork)? else {
        return Err("the session did not return its released work".into());
    };
    let mut issued: Vec<_> = work
        .into_iter()
        .map(|w| (w.method, w.url, w.body))
        .collect();
    // Injected HTTP requests have already left the session's pending-work queue.
    let table = faults.lock();
    for hit in &table.hits[*observed_hits..] {
        if matches!(
            hit.reply,
            exact_engine_api::Reply::Response { .. } | exact_engine_api::Reply::Failed { .. }
        ) {
            issued.push((
                hit.work.method.clone(),
                hit.work.url.clone(),
                hit.work.body.clone(),
            ));
        }
    }
    *observed_hits = table.hits.len();
    Ok(issued)
}

fn format_requests(issued: &[(String, String, Vec<u8>)]) -> String {
    if issued.is_empty() {
        return "no HTTP requests".into();
    }
    issued
        .iter()
        .map(|(method, url, body)| {
            format!("{method} {url} {}", String::from_utf8_lossy(body))
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn run_lines(
    client: &mut Client,
    test: &TestDecl,
    faults: &Faults,
    app: &Path,
    assertions: &mut Vec<String>,
) -> Result<(), String> {
    let (launch, steps) = test.steps.split_at(
        test.steps
            .iter()
            .take_while(|step| contract_syntax::is_launch(step))
            .count(),
    );
    let mut location = "/";
    for step in launch {
        match step {
            Step::At { location: at, .. } => location = at,
            Step::BeforeData { .. } => {}
            Step::Size { width, height, .. } => resize(client, *width, *height)?,
            _ if faults.lock().arm(step) => {}
            _ => {
                return Err(format!(
                    "the hostless test cannot launch with {}",
                    step.kind()
                ))
            }
        }
    }
    open(client, location)?;
    let has_request_assertions = steps.iter().any(|step| {
        matches!(
            step,
            Step::ExpectRequest { .. } | Step::ExpectNoRequests { .. }
        )
    });
    let mut observed_hits = 0;
    let mut take_requests =
        |client: &mut Client| take_work_requests(client, faults, &mut observed_hits);
    let known_ids = std::cell::LazyCell::new(|| authored_test_ids(app));
    for step in steps {
        if faults.lock().arm(step) {
            continue;
        }
        match step {
            Step::ExpectTree {
                target, present, ..
            } => {
                let node = find(client, target)?;
                if *present != node.is_some() {
                    let verb = if *present { "have" } else { "omit" };
                    assertions.push(format!("expected tree to {verb} {target:?}"));
                }
            }
            Step::ExpectLayout {
                target,
                dimension,
                comparison,
                value,
                tolerance,
                ..
            } => {
                let mut measures = vec![(target.clone(), dimension.clone())];
                if let LayoutOperand::BoxMeasure {
                    target, dimension, ..
                } = value
                {
                    measures.push((target.clone(), dimension.clone()));
                }
                let Answer::Layout(read) = call(client, Op::Layout(measures))? else {
                    return Err("the session did not return layout measurements".into());
                };
                let observed = match read {
                    Ok(values) => values,
                    Err(reason) => {
                        assertions.push(reason);
                        continue;
                    }
                };
                let (actual, expected) = match (observed.as_slice(), value) {
                    ([actual], LayoutOperand::Points(wanted)) => (*actual, *wanted),
                    ([actual, other], LayoutOperand::BoxMeasure { offset, .. }) => {
                        // Compare the measured gap to the offset so a small offset is not
                        // lost when added to a large viewport coordinate.
                        (*actual - *other, offset.unwrap_or(0.))
                    }
                    _ => return Err("the session returned an incomplete layout measurement".into()),
                };
                let within = tolerance.unwrap_or(0.);
                let (holds, sign) = match comparison {
                    StateComparison::Equal => (
                        expected >= actual - within && expected <= actual + within,
                        "==",
                    ),
                    StateComparison::AtLeast => (actual + within >= expected, ">="),
                    StateComparison::AtMost => (actual - within <= expected, "<="),
                    StateComparison::In => {
                        return Err("layout requires a numeric comparison".into())
                    }
                };
                if !holds {
                    let left = match value {
                        LayoutOperand::Points(_) => format!("{target:?} {dimension}"),
                        LayoutOperand::BoxMeasure {
                            target: other,
                            dimension: measure,
                            ..
                        } => format!("the gap from {other:?} {measure} to {target:?} {dimension}"),
                    };
                    assertions.push(format!("expected {left} {sign} {expected} within {within} points, measured {actual}"));
                }
            }
            Step::ExpectText { target, value, .. } => match find(client, target)? {
                Some(node) => {
                    let actual = match call(client, Op::Sync(Question::Text { node }))? {
                        Answer::Answered(Answered::Texts(text)) => text.join(" "),
                        _ => return Err(format!("could not read text for {target:?}")),
                    };
                    if actual != *value {
                        assertions.push(format!(
                            "expected text {target:?} to be {value:?}, got Some({actual:?})"
                        ));
                    }
                }
                None => {
                    let hint = did_you_mean(target, &known_ids);
                    assertions.push(format!(
                        "expected text {target:?} to be {value:?}, but no node has testId {target:?}{hint}"
                    ));
                }
            },
            Step::ExpectWakelock { held, .. } => {
                // The session's committed wake result, the one a UIKit host applies
                // (LLP 1172.008.001 D2), not whether a platform granted it.
                let state = match call(client, Op::Sync(Question::Wakelock))? {
                    Answer::Answered(Answered::Wakelock(state)) => state,
                    _ => return Err("the session did not answer its wake result".into()),
                };
                if state.held != *held {
                    let (want, got) = match held {
                        true => ("held", "released"),
                        false => ("released", "held"),
                    };
                    assertions.push(format!(
                        "expected wakelock {want}, the session has it {got}"
                    ));
                }
            }
            Step::ExpectNoRequests { .. } => {
                let issued = take_requests(client)?;
                if !issued.is_empty() {
                    assertions.push(format!(
                        "expected no HTTP requests, released {}",
                        format_requests(&issued)
                    ));
                }
            }
            Step::ExpectRequest {
                method, url, body, ..
            } => {
                let expected = crate::request_json::parse_expected(body.as_deref())?;
                let issued = take_requests(client)?;
                if !crate::request_json::matches_request(method, url, expected.as_ref(), &issued)? {
                    let wanted = match body {
                        Some(b) => format!("exactly one {method} {url} {b}"),
                        None => format!("exactly one {method} {url}"),
                    };
                    let body_hint = match (body, issued.as_slice()) {
                        (None, [(m, u, b)]) if m == method && u == url && !b.is_empty() => {
                            " (request carried a JSON body; include the expected body after the URL)"
                        }
                        _ => "",
                    };
                    assertions.push(format!(
                        "expected {wanted}, released {}{body_hint}",
                        format_requests(&issued)
                    ));
                }
            }
            _ => {
                if has_request_assertions
                    && matches!(
                        step,
                        Step::Tap { .. } | Step::Type { .. } | Step::Back { .. }
                    )
                {
                    let _ = take_requests(client)?;
                }
                if let Err(err) = run_step(client, step) {
                    let target = match step {
                        Step::Tap { target, .. } | Step::Type { target, .. } => {
                            Some(target.as_str())
                        }
                        _ => None,
                    };
                    let hint = target
                        .filter(|_| {
                            err.contains("found no control") || err.contains("found no field")
                        })
                        .map(|t| did_you_mean(t, &known_ids))
                        .unwrap_or_default();
                    return Err(format!("{err}{hint}"));
                }
            }
        }
    }
    Ok(())
}

fn call(client: &Client, op: Op) -> Result<Answer, String> {
    client.call(op).map_err(|refusal| refusal.message)
}

fn find(client: &Client, target: &str) -> Result<Option<u32>, String> {
    let question = Question::Find {
        test_id: target.into(),
    };
    match call(client, Op::Sync(question))? {
        Answer::Answered(Answered::Node(node)) => Ok(node),
        _ => Err(format!("could not read the test witness {target:?}")),
    }
}

fn open(client: &Client, location: &str) -> Result<(), String> {
    match call(client, Op::Open(location.into()))? {
        Answer::Opened(Ok(_)) => settle(client),
        Answer::Opened(Err(why)) => Err(format!(
            "the Contract test could not open {location}: {}",
            why.refusal().detail
        )),
        _ => Err(format!("the Contract test could not open {location}")),
    }
}

fn resize(client: &Client, width: f64, height: f64) -> Result<(), String> {
    let viewport = exact_engine_api::Viewport {
        width: width as f32,
        height: height as f32,
        ..exact_engine_api::DEFAULT_VIEWPORT
    };
    match call(client, Op::Resize(viewport))? {
        Answer::Verdict(Verdict::Accepted) => Ok(()),
        _ => Err(format!(
            "the session refused the {width} by {height} viewport"
        )),
    }
}

/// The steps shared by the authored test runner and the verifier's replays.
pub fn run_step(client: &Client, step: &Step) -> Result<(), String> {
    let event = match step {
        Step::At { location, .. } => return open(client, location),
        Step::Resize { width, height, .. } => return resize(client, *width, *height),
        Step::Tap {
            form: TapForm::Press,
            target,
            modifiers,
            ..
        } if modifiers.is_empty() => {
            let node = find(client, target)?
                .ok_or_else(|| format!("the Contract test found no control {target:?}"))?;
            Event::Press { node }
        }
        Step::Type {
            target,
            text,
            append,
            ..
        } => {
            let node = find(client, target)?
                .ok_or_else(|| format!("the Contract test found no field {target:?}"))?;
            let text = if *append {
                let current = match call(client, Op::Sync(Question::Text { node }))? {
                    Answer::Answered(Answered::Texts(parts)) => parts.join(""),
                    _ => return Err(format!("could not read field text for {target:?}")),
                };
                format!("{current}{text}")
            } else {
                text.clone()
            };
            Event::Text { node, text }
        }
        Step::Back { .. } => Event::Back,
        Step::Clock { arg, .. } if arg == "data" || arg == "settle" => return settle(client),
        Step::Clock { arg, .. } => {
            let by_ms = arg
                .strip_prefix('+')
                .and_then(|ms| ms.parse::<f64>().ok())
                .filter(|ms| ms.is_finite() && *ms >= 0.)
                .ok_or("the test needs a finite nonnegative clock advance")?;
            Event::Clock { by_ms: Some(by_ms) }
        }
        Step::BeforeData { .. } => return Ok(()),
        _ => return Err(format!("the hostless test cannot run {}", step.kind())),
    };
    if !matches!(
        call(client, Op::Input(event))?,
        Answer::Verdict(Verdict::Accepted)
    ) {
        return Err(format!("the Contract test's {} was refused", step.kind()));
    }
    settle(client)
}

pub fn settle(client: &Client) -> Result<(), String> {
    loop {
        let Answer::Calls(calls) = call(client, Op::Calls)? else {
            return Err("the session did not list its calls".into());
        };
        let Some(call) = calls.iter().find(|c| c.settled == "outstanding") else {
            return Ok(());
        };
        client
            .call(Op::Wait {
                until: crate::api::Until::Settled(call.ticket),
                within_ms: 30_000,
                host: None,
            })
            .map_err(|refusal| refusal.message)?;
    }
}

pub(crate) struct Dir(PathBuf);

impl Dir {
    pub(crate) fn fresh() -> Result<Self, String> {
        use std::hash::{BuildHasher, RandomState};

        let random = RandomState::new();
        for attempt in 0..100u32 {
            let name = format!("exact-test-{:016x}", random.hash_one(attempt));
            let dir = std::env::temp_dir().join(name);
            match std::fs::create_dir(&dir) {
                Ok(()) => return Ok(Self(dir)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.to_string()),
            }
        }
        Err("no free directory for a test session".into())
    }

    #[cfg(test)]
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
#[path = "test_driver_tests.rs"]
mod tests;
