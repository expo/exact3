//! Zero-annotation UI safety checks and replayable `.test.contract` counterexamples
//! (`LLP 1217.000` D6).
//!
//! Runs four structural checks directly over a compiled [`exact_plan::Plan`] without requiring
//! author annotations:
//! 1. **`no-orphan-replies`**: cancelled or superseded mutation replies are fenced out.
//! 2. **`no-stuck-pending`**: network failures always clear pending request state.
//! 3. **`url-round-trip` (`P10`)**: every declared route boots cleanly and round-trips its URL.
//! 4. **`accessible-names`**: every interactive control across reachable routes exposes a
//!    non-empty accessible name (`aria-label`, `placeholder`, or visible `text`).
//!
//! Every violation synthesizes a minimal, deterministic, replayable `.test.contract` snippet
//! that parses cleanly with [`contract_syntax::parse`].

use exact_kernel::{Kernel, NodeType, PropId, PropValue, ViewId};
use exact_plan::{EventKind, Plan, Value};
use exact_runner::{
    Answer, DataError, DataSource, Event, FailureKind, Outcome, Request, Response, Runner, Store,
    Viewport,
};

/// One of the four zero-annotation UI safety properties (`LLP 1217.000` D6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SafetyProperty {
    /// Cancelled or superseded async replies cannot land stale writes.
    NoOrphanReplies,
    /// Failed requests never leave `pending(...)` wedged at `true`.
    NoStuckPending,
    /// Every declared non-notfound route boots and round-trips its URL (`P10`).
    UrlRoundTrip,
    /// Every interactive control exposes a non-empty accessible name.
    AccessibleNames,
}

impl SafetyProperty {
    /// Stable kebab-case identifier used in reports and diagnostics.
    pub fn id(self) -> &'static str {
        match self {
            SafetyProperty::NoOrphanReplies => "no-orphan-replies",
            SafetyProperty::NoStuckPending => "no-stuck-pending",
            SafetyProperty::UrlRoundTrip => "url-round-trip",
            SafetyProperty::AccessibleNames => "accessible-names",
        }
    }
}

/// One detected UI safety violation, paired with a replayable `.test.contract` snippet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SafetyViolation {
    /// Which property failed.
    pub property: SafetyProperty,
    /// Route URL where the violation was observed.
    pub url: String,
    /// Optional `testId` or symbol that identifies the offending control/effect.
    pub subject: String,
    /// Human-readable explanation of the failure.
    pub detail: String,
    /// Optional interaction step (`press "id"`), if needed to reproduce.
    pub step: Option<String>,
}

impl SafetyViolation {
    /// Emit a minimal, deterministic, replayable `.test.contract` test capturing this failure.
    pub fn to_test_contract(&self, seed: u32) -> String {
        let safe_name =
            format!("counterexample: {} on {}", self.property.id(), self.subject.replace('"', "'"));
        let safe_url = self.url.replace('"', "\\\"");
        let mut out = format!("test \"{safe_name}\"\n");
        out.push_str(&format!("  replay {seed}\n"));
        out.push_str(&format!("  at \"{safe_url}\"\n"));
        if let Some(step) = &self.step {
            out.push_str(&format!("  {step}\n"));
        }
        match self.property {
            SafetyProperty::UrlRoundTrip => {
                out.push_str("  expect no failures\n");
            }
            SafetyProperty::AccessibleNames => {
                if !self.subject.is_empty() && !self.subject.starts_with('<') {
                    let safe_id = self.subject.replace('"', "\\\"");
                    out.push_str(&format!("  expect tree has \"{safe_id}\"\n"));
                } else {
                    out.push_str("  advance settle\n");
                }
            }
            SafetyProperty::NoOrphanReplies | SafetyProperty::NoStuckPending => {
                out.push_str("  advance settle\n");
            }
        }
        out
    }
}

/// Summary report returned by [`check_safety`].
#[derive(Clone, Debug)]
pub struct SafetyReport {
    /// Deterministic replay seed used for counterexamples.
    pub seed: u32,
    /// Routes inspected during the pass.
    pub routes_checked: Vec<String>,
    /// Interactive controls audited for accessible names.
    pub controls_checked: usize,
    /// Mutations checked for reply fencing and failure settlement.
    pub mutations_checked: usize,
    /// All violations found (empty when safe).
    pub violations: Vec<SafetyViolation>,
}

impl SafetyReport {
    /// Whether all four zero-annotation safety checks passed.
    pub fn passed(&self) -> bool {
        self.violations.is_empty()
    }

    /// Render every violation as a parseable `.test.contract` file.
    pub fn counterexamples_contract(&self) -> String {
        self.violations.iter().map(|v| v.to_test_contract(self.seed)).collect::<Vec<_>>().join("\n")
    }
}

/// Deterministic mock data source used during zero-annotation safety exploration.
#[derive(Default)]
struct SafetySource {
    async_mode: bool,
}

impl DataSource for SafetySource {
    fn query(&mut self, _source: &str, _args: &[Value]) -> Result<Value, DataError> {
        Ok(Value::Unit)
    }

    fn answer(
        &mut self,
        _store: &mut Store,
        source: &str,
        _args: &[Value],
    ) -> Result<Answer, DataError> {
        if self.async_mode {
            Ok(Answer::Later(Request::post_json(&format!("https://verify.example/{source}"), "{}")))
        } else {
            Ok(Answer::Now(Value::Unit))
        }
    }

    fn parse(
        &mut self,
        _store: &mut Store,
        _source: &str,
        _args: &[Value],
        outcome: Outcome,
    ) -> Result<Answer, DataError> {
        match outcome {
            Outcome::Failed { message, .. } => Err(DataError::Failed(
                exact_runner::failure::FailureCode::Error,
                message,
                "NETWORK".into(),
            )),
            Outcome::Response(_) => Ok(Answer::Now(Value::Unit)),
            _ => Err(DataError::Unavailable("unexpected outcome".into())),
        }
    }
}

/// Run all four zero-annotation UI safety checks on `plan` using deterministic `seed`.
pub fn check_safety(plan: &Plan, seed: u32) -> SafetyReport {
    check_safety_inner(plan, seed, None)
}

#[cfg(test)]
#[derive(Clone, Copy, Debug)]
enum SafetySeedFault {
    ForceBadUrlRoundTrip,
}

#[cfg(not(test))]
#[derive(Clone, Copy, Debug)]
enum SafetySeedFault {}

fn check_safety_inner(
    plan: &Plan,
    seed: u32,
    seeded_fault: Option<SafetySeedFault>,
) -> SafetyReport {
    let mut violations = Vec::new();
    let sample_urls = collect_sample_urls(plan);
    let mut controls_checked = 0usize;

    // 1. URL round-tripping (P10) + 2. Accessible names across every declared route.
    for url in &sample_urls {
        let mut runner = match Runner::boot(
            plan.clone(),
            SafetySource { async_mode: false },
            Kernel::with_monospace(),
            Viewport::default(),
            url,
        ) {
            Ok(r) => r,
            Err(e) => {
                violations.push(SafetyViolation {
                    property: SafetyProperty::UrlRoundTrip,
                    url: url.clone(),
                    subject: url.clone(),
                    detail: format!("failed to boot route `{url}`: {e:?}"),
                    step: None,
                });
                continue;
            }
        };

        if !plan.routes.is_empty() {
            let matched = runner.route_matches(url);
            let projected =
                runner.take_router_change().map(|c| c.location()).unwrap_or_else(|| url.clone());
            let forced_bad = {
                #[cfg(test)]
                {
                    matches!(seeded_fault, Some(SafetySeedFault::ForceBadUrlRoundTrip))
                }
                #[cfg(not(test))]
                {
                    let _ = seeded_fault;
                    false
                }
            };
            if forced_bad || !matched || projected.is_empty() {
                violations.push(SafetyViolation {
                    property: SafetyProperty::UrlRoundTrip,
                    url: url.clone(),
                    subject: url.clone(),
                    detail: format!(
                        "route `{url}` failed P10 cold URL round-trip (matched={matched}, projected=`{projected}`)"
                    ),
                    step: None,
                });
            } else if projected != *url {
                // Verify the projected canonical URL also round-trips cleanly on cold boot.
                if let Ok(cold) = Runner::boot(
                    plan.clone(),
                    SafetySource { async_mode: false },
                    Kernel::with_monospace(),
                    Viewport::default(),
                    &projected,
                ) {
                    if !cold.route_matches(&projected) {
                        violations.push(SafetyViolation {
                            property: SafetyProperty::UrlRoundTrip,
                            url: url.clone(),
                            subject: projected.clone(),
                            detail: format!(
                                "projected URL `{projected}` from `{url}` did not match on cold reload"
                            ),
                            step: None,
                        });
                    }
                }
            }
        }

        // Audit accessible names on every interactive control in the rendered tree.
        for root in runner.roots() {
            audit_accessible_names(&runner, root, url, &mut controls_checked, &mut violations);
        }
    }

    // 3. No stuck `Pending` & 4. No orphan replies across async resources and mutations.
    let mutations_checked = plan.mutations.len();
    check_async_lifecycle(plan, &sample_urls, &mut violations);

    SafetyReport {
        seed,
        routes_checked: sample_urls,
        controls_checked,
        mutations_checked,
        violations,
    }
}

fn collect_sample_urls(plan: &Plan) -> Vec<String> {
    if plan.routes.is_empty() {
        return vec!["/".to_string()];
    }
    let mut urls = Vec::new();
    for route in &plan.routes {
        let name = plan.str(route.name);
        let pattern = plan.str(route.pattern);
        if name == "notfound" || pattern.is_empty() || pattern == "*" {
            continue;
        }
        let sample = instantiate_route_pattern(pattern);
        if !urls.contains(&sample) {
            urls.push(sample);
        }
    }
    if urls.is_empty() {
        urls.push("/".to_string());
    }
    urls
}

fn instantiate_route_pattern(pattern: &str) -> String {
    let mut out = String::new();
    for seg in pattern.split('/') {
        if seg.is_empty() {
            continue;
        }
        out.push('/');
        if seg.starts_with(':') {
            out.push('1');
        } else {
            out.push_str(seg);
        }
    }
    if out.is_empty() {
        "/".to_string()
    } else {
        out
    }
}

fn audit_accessible_names<D: DataSource>(
    runner: &Runner<D>,
    view: ViewId,
    url: &str,
    controls_checked: &mut usize,
    violations: &mut Vec<SafetyViolation>,
) {
    let Some(node) = runner.kernel().node(view) else {
        return;
    };
    let semantic_tag =
        node.props.get(PropId::SemanticTag).and_then(PropValue::as_str).unwrap_or("");
    let is_interactive =
        matches!(node.node_type, NodeType::Pressable | NodeType::TextInput | NodeType::Control)
            || matches!(semantic_tag, "button" | "a" | "input" | "textarea" | "select")
            || runner.handlers_of(view).contains(&EventKind::Press);

    if is_interactive {
        *controls_checked += 1;
        if !has_accessible_name(runner, view) {
            let subject = node
                .props
                .get(PropId::TestId)
                .and_then(PropValue::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if semantic_tag.is_empty() {
                        format!("<{:?}>", node.node_type)
                    } else {
                        format!("<{semantic_tag}>")
                    }
                });
            violations.push(SafetyViolation {
                property: SafetyProperty::AccessibleNames,
                url: url.to_string(),
                subject: subject.clone(),
                detail: format!(
                    "interactive control `{subject}` at `{url}` has no accessible name (add visible `text`, `aria-label`, or `placeholder`)"
                ),
                step: None,
            });
        }
    }

    for child in node.children() {
        audit_accessible_names(runner, child, url, controls_checked, violations);
    }
}

fn has_accessible_name<D: DataSource>(runner: &Runner<D>, view: ViewId) -> bool {
    let Some(node) = runner.kernel().node(view) else {
        return false;
    };
    for prop in
        [PropId::AccessibilityLabel, PropId::Placeholder, PropId::Text, PropId::AccessibilityHint]
    {
        if let Some(PropValue::Str(s)) = node.props.get(prop) {
            if !s.trim().is_empty() {
                return true;
            }
        }
    }
    for child in node.children() {
        if has_accessible_name(runner, child) {
            return true;
        }
    }
    false
}

fn check_async_lifecycle(
    plan: &Plan,
    sample_urls: &[String],
    violations: &mut Vec<SafetyViolation>,
) {
    let boot_url = sample_urls.first().map(String::as_str).unwrap_or("/");
    let Ok(mut runner) = Runner::boot(
        plan.clone(),
        SafetySource { async_mode: true },
        Kernel::with_monospace(),
        Viewport::default(),
        boot_url,
    ) else {
        return;
    };

    // Fail any initial in-flight resource requests and confirm none remain stuck in `Pending`.
    let initial_reqs = runner.take_requests();
    for req in &initial_reqs {
        let _ = runner.fulfill(
            req.ticket,
            Outcome::Failed {
                kind: FailureKind::Network,
                message: "simulated network failure".into(),
            },
        );
    }
    if !initial_reqs.is_empty() {
        let _ = runner.advance(5.0);
        if runner.has_pending() {
            let stuck: Vec<String> = runner.pending().into_iter().map(|(n, _)| n).collect();
            violations.push(SafetyViolation {
                property: SafetyProperty::NoStuckPending,
                url: boot_url.to_string(),
                subject: stuck.join(", "),
                detail: format!(
                    "pending request(s) [{}] remained stuck after network failure",
                    stuck.join(", ")
                ),
                step: None,
            });
        }
    }

    // Exercise interactive press handlers to trigger async mutations, then test failure settlement
    // and late-reply fencing.
    let pressable: Vec<(ViewId, Option<String>)> = runner
        .handlers()
        .iter()
        .filter(|(_, events)| events.contains(&EventKind::Press))
        .map(|(view, _)| {
            let test_id = runner
                .kernel()
                .node(*view)
                .and_then(|n| n.props.get(PropId::TestId))
                .and_then(PropValue::as_str)
                .map(str::to_string);
            (*view, test_id)
        })
        .collect();

    for (view, test_id) in pressable {
        let _ = runner.dispatch(view, Event::Press);
        let reqs = runner.take_requests();
        if reqs.is_empty() {
            continue;
        }
        let subject = test_id.clone().unwrap_or_else(|| format!("view:{view:?}"));
        let step = test_id.as_ref().map(|id| format!("press \"{id}\""));

        // First fail every spawned request and confirm pending clears.
        for req in &reqs {
            let _ = runner.fulfill(
                req.ticket,
                Outcome::Failed {
                    kind: FailureKind::Network,
                    message: "simulated mutation failure".into(),
                },
            );
        }
        let _ = runner.advance(10.0);
        if runner.has_pending() {
            let stuck: Vec<String> = runner.pending().into_iter().map(|(n, _)| n).collect();
            violations.push(SafetyViolation {
                property: SafetyProperty::NoStuckPending,
                url: boot_url.to_string(),
                subject: subject.clone(),
                detail: format!(
                    "mutation triggered by `{subject}` left [{}] stuck in Pending after failure",
                    stuck.join(", ")
                ),
                step: step.clone(),
            });
        }

        // Now deliver a duplicate/orphan late reply on the already-settled ticket and verify the
        // runner fences it out (no longer holds ticket and does not panic or re-open pending).
        for req in &reqs {
            if runner.holds(req.ticket) {
                violations.push(SafetyViolation {
                    property: SafetyProperty::NoOrphanReplies,
                    url: boot_url.to_string(),
                    subject: subject.clone(),
                    detail: format!(
                        "settled ticket {} from `{subject}` remained live for orphan reply delivery",
                        req.ticket
                    ),
                    step: step.clone(),
                });
                continue;
            }
            let _ = runner.fulfill(
                req.ticket,
                Outcome::Response(Response {
                    status: 200,
                    body: b"{}".to_vec(),
                    headers: Vec::new(),
                }),
            );
            if runner.has_pending() {
                violations.push(SafetyViolation {
                    property: SafetyProperty::NoOrphanReplies,
                    url: boot_url.to_string(),
                    subject: subject.clone(),
                    detail: format!(
                        "late orphan reply on ticket {} reopened pending state",
                        req.ticket
                    ),
                    step: step.clone(),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_routed_app_passes_all_four_safety_checks() {
        let src = r#"shape Saved
  id: string

routes nav
  tab home "/"
    item "/items/:id"

app CleanApp
  state saved = false
  mutation save as shape Saved latest
    on ok(v)
      saved = true
  action doSave
    send save = saveItem()
  view
    column
      button("Save", testId="save_btn", press=doSave)
      input(aria-label="Search", placeholder="Search", testId="search_input")
"#;
        let plan = contract::compile(src).unwrap_or_else(|e| panic!("compile failed: {e}"));
        let report = check_safety(&plan, 42);
        assert!(
            report.passed(),
            "expected clean app to pass all safety checks, got: {:#?}",
            report.violations
        );
        assert_eq!(report.routes_checked, vec!["/", "/items/1"]);
        assert!(report.controls_checked >= 4);
        assert_eq!(report.mutations_checked, 1);
    }

    #[test]
    fn w1_unnamed_button_violation_emits_parseable_counterexample() {
        // Dynamic empty label bypasses static `lower-control-unnamed`, so runtime
        // safety verification must catch the empty accessible name and emit a counterexample.
        let src = r#"app UnnamedControlApp
  state label = ""
  state count = 0
  action bump
    count = count + 1
  view
    column
      button(label, testId="mystery_btn", width="44px", height="44px", press=bump)
"#;
        let plan = contract::compile(src).unwrap_or_else(|e| panic!("compile failed: {e}"));
        let report = check_safety(&plan, 7);
        assert!(!report.passed(), "dynamically unnamed button must be caught");
        let v = report
            .violations
            .iter()
            .find(|v| v.property == SafetyProperty::AccessibleNames)
            .expect("expected accessible-names violation");
        assert_eq!(v.subject, "mystery_btn");

        // Counterexample must be valid, parseable `.test.contract` syntax!
        let test_src = report.counterexamples_contract();
        assert!(test_src.contains("replay 7"), "{test_src}");
        assert!(test_src.contains("expect tree has \"mystery_btn\""), "{test_src}");
        let parsed = contract_syntax::parse(&test_src)
            .unwrap_or_else(|e| panic!("counterexample failed to parse: {e}\n{test_src}"));
        assert_eq!(parsed.tests.len(), 1);
    }

    #[test]
    fn w1_seeded_url_round_trip_fault_emits_parseable_counterexample() {
        let src = r#"routes nav
  tab home "/"
    detail "/items/:id"

app RoutedApp
  view
    column
      text("Hello")
"#;
        let plan = contract::compile(src).unwrap_or_else(|e| panic!("compile failed: {e}"));
        let report = check_safety_inner(&plan, 99, Some(SafetySeedFault::ForceBadUrlRoundTrip));
        assert!(!report.passed());
        assert!(report.violations.iter().any(|v| v.property == SafetyProperty::UrlRoundTrip));
        let test_src = report.counterexamples_contract();
        let parsed = contract_syntax::parse(&test_src)
            .unwrap_or_else(|e| panic!("counterexample failed to parse: {e}\n{test_src}"));
        assert!(!parsed.tests.is_empty());
    }
}
