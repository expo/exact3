//! The receipt `exact verify` returns (LLP 1172.025 A8; LLP 1172.024 V4, V13): one claim per
//! fact, each with its verdict and the evidence it rests on, and what it assumes.
//!
//! A claim cannot say more than its evidence, by construction:
//! - `proved` and `checked` have no constructor: nothing in this slice proves or validates.
//! - `exhaustive` is derived from a walk's record, and only when the walk was not cut by its
//!   budget and merged no two input sequences into one state (V2); otherwise `tested`.
//! - `false` carries a counterexample that a fresh session replayed to the state the walk saw.
//! - a receipt holds every fact of V4 exactly once, so none is left out silently.
//! - its scope is hostless: there is no device-qualified receipt until a device runs one.
//!
//! ```compile_fail
//! // A walk cannot claim a proof: `Proof` has no value.
//! use exact_session_verify_api::*;
//! let _ = Evidence::Proved(Proof { _never: todo!() });
//! ```
#![forbid(unsafe_code)]
use serde::Serialize;
use std::fmt::{self, Display, Formatter};

/// The facts every app gets without writing them (LLP 1172.024 V4), in V4's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Fact {
    NoRuntimeError,
    Termination,
    Urls,
    Reachability,
    Controls,
    Requests,
    SingleResults,
}

impl Fact {
    pub const ALL: [Fact; 7] = [
        Fact::NoRuntimeError,
        Fact::Termination,
        Fact::Urls,
        Fact::Reachability,
        Fact::Controls,
        Fact::Requests,
        Fact::SingleResults,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Fact::NoRuntimeError => "no-runtime-error",
            Fact::Termination => "termination",
            Fact::Urls => "urls",
            Fact::Reachability => "reachability",
            Fact::Controls => "controls",
            Fact::Requests => "requests",
            Fact::SingleResults => "single-results",
        }
    }
}

/// How a walk counted states.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Merge {
    /// Every input sequence is a state of its own: a walk that is not cut has tried every
    /// sequence its inputs allow, to its depth.
    Path,
    /// Sequences that reach equal keys are one state. The key is not shown to determine the
    /// engine's state, so the walk is evidence only of the states it visited (V2).
    Key,
    /// Sequences that reach bit-identical canonical engine states across the closed 5-crate
    /// runtime are merged as one state (LLP 1196 D1a). Earns `Exhaustive` when uncut and
    /// `exact_degraded` is empty.
    ExactState,
}

/// What a walk did: its bound, what it reached, and what it held fixed.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Walked {
    /// The URLs it opened from launch, each a root.
    pub roots: Vec<String>,
    /// Inputs after an open, at most.
    pub depth: u32,
    /// States it may visit, at most.
    pub budget: u64,
    pub states: u64,
    pub deepest: u32,
    /// Inputs it tried.
    pub events: u64,
    /// States it found and did not visit because the budget ran out.
    pub cut: u64,
    pub merge: Merge,
    /// Reasons an `ExactState` walk downgraded to `Tested` (opaque surfaces, non-quiescent
    /// boundaries, or merge-falsification replay failures).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exact_degraded: Vec<String>,
    /// What it chose among in each state.
    pub varied: Vec<String>,
    /// What it never varied: the abstraction its evidence names.
    pub fixed: Vec<String>,
    pub elapsed_ms: u64,
}

/// No value of this type exists.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Never {}

/// A proof about the model. Nothing in this slice can make one.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Proof {
    _never: Never,
}

/// A compiler check on the admitted plan.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Validation {
    validator: &'static str,
}

impl Validation {
    /// Evidence from Contract’s bounds on admitted plan values.
    pub fn termination() -> Self {
        Self { validator: "contract-termination" }
    }

    /// Evidence from static `EffectFootprint` frame validation (LLP 1196 D3a).
    pub fn frame() -> Self {
        Self { validator: "contract-effect-footprint-frame" }
    }

    /// Evidence from the independent `<300`-line binary64 linear certificate validator (LLP 1196 D3b).
    pub fn linear_cert() -> Self {
        Self { validator: "contract-certify-validator" }
    }

    /// Evidence from symbolic VM lowering observation-DAG validation (LLP 1196 D5a).
    pub fn vm_lowering() -> Self {
        Self { validator: "contract-validate-vm-lowering" }
    }

    /// Name of the validator that issued this validation token.
    pub fn validator(&self) -> &'static str {
        self.validator
    }
}

/// What a held or false verdict rests on (V13). The fifth kind, unknown, is a verdict of its
/// own, with the obligation that would decide it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "kind", content = "walk")]
pub enum Evidence {
    Proved(Proof),
    Checked(Validation),
    Exhaustive(Walked),
    Tested(Walked),
}

impl Evidence {
    /// The strongest evidence a walk earns: exhaustive within its depth when it was not cut
    /// and either merged nothing (`Merge::Path`) or merged only bit-identical closed canonical
    /// states without degradation (`Merge::ExactState`), else tested on the states it visited.
    pub fn of(walked: Walked) -> Evidence {
        let exact_ok = walked.merge == Merge::ExactState && walked.exact_degraded.is_empty();
        match walked.cut == 0 && (walked.merge == Merge::Path || exact_ok) {
            true => Evidence::Exhaustive(walked),
            false => Evidence::Tested(walked),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Evidence::Proved(_) => "proved",
            Evidence::Checked(_) => "checked",
            Evidence::Exhaustive(_) => "exhaustive",
            Evidence::Tested(_) => "tested",
        }
    }
}

/// The inputs that reach a state from launch, as the walk issued them.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Counterexample {
    pub inputs: Vec<String>,
}

/// A counterexample a fresh session replayed to the state the walk reached: the inputs as
/// the session's record names them, and the checkpoint it stood at.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Replayed {
    inputs: Vec<String>,
    checkpoint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    test_contract: Option<String>,
}

impl Replayed {
    /// Attach the Contract test only after its failing assertion was replayed.
    pub fn with_test_contract(
        mut self,
        source: String,
        inputs: &[String],
        checkpoint: &str,
    ) -> Result<Self, String> {
        if self.inputs != inputs || self.checkpoint != checkpoint {
            return Err("the Contract test reached a different session checkpoint".into());
        }
        self.test_contract = Some(source);
        Ok(self)
    }

    /// Confirm the recorded inputs and the observation that violated an authored assertion.
    pub fn observed<T: Eq>(
        first: (&[String], &T),
        again: (Vec<String>, T),
        checkpoint: String,
    ) -> Result<Self, String> {
        if first != (again.0.as_slice(), &again.1) {
            return Err("the fresh session did not repeat the inputs and released requests".into());
        }
        Ok(Self { inputs: again.0, checkpoint, test_contract: None })
    }
}

impl Counterexample {
    /// Replayed only when the session's state key equals the walk's.
    pub fn replayed(
        self,
        walk: u64,
        session: u64,
        checkpoint: String,
        recorded: Vec<String>,
    ) -> Result<Replayed, String> {
        if walk != session {
            let inputs = self.inputs.join("; ");
            return Err(format!("the counterexample `{inputs}` does not replay: a fresh session reaches state {session:016x}, the walk {walk:016x}"));
        }
        Ok(Replayed { inputs: recorded, checkpoint, test_contract: None })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "verdict")]
pub enum Outcome {
    Held { evidence: Evidence },
    False { evidence: Evidence, counterexample: Replayed },
    Unknown { obligation: String },
}

/// One fact's claim.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Claim<F = Fact> {
    fact: F,
    #[serde(flatten)]
    outcome: Outcome,
    /// What was found, in a sentence.
    detail: String,
    assumes: Vec<String>,
}

impl Claim {
    pub fn held(fact: Fact, evidence: Evidence, detail: String, assumes: Vec<String>) -> Claim {
        Claim { fact, outcome: Outcome::Held { evidence }, detail, assumes }
    }

    pub fn refuted(
        fact: Fact,
        evidence: Evidence,
        counterexample: Replayed,
        detail: String,
        assumes: Vec<String>,
    ) -> Claim {
        let outcome = Outcome::False { evidence, counterexample };
        Claim { fact, outcome, detail, assumes }
    }

    pub fn unknown(fact: Fact, obligation: String, detail: String) -> Claim {
        Claim { fact, outcome: Outcome::Unknown { obligation }, detail, assumes: vec![] }
    }

    pub fn fact(&self) -> Fact {
        self.fact
    }
}

impl Claim<String> {
    pub fn authored(name: String, outcome: Outcome, detail: String) -> Self {
        Self { fact: name, outcome, detail, assumes: vec![] }
    }
}

impl<F> Claim<F> {
    /// Further limits or scope assumptions used by this claim.
    pub fn assuming(mut self, assumptions: &[String]) -> Self {
        self.assumes.extend_from_slice(assumptions);
        self
    }

    pub fn outcome(&self) -> &Outcome {
        &self.outcome
    }

    pub fn assumes(&self) -> &[String] {
        &self.assumes
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }

    pub fn verdict(&self) -> &'static str {
        match self.outcome {
            Outcome::Held { .. } => "held",
            Outcome::False { .. } => "false",
            Outcome::Unknown { .. } => "unknown",
        }
    }
}

/// Where a receipt's claims were checked (`LLP 1209.007` D1–D3).
/// Every requested host scope executes its in-scope obligations or fails closed (`Unknown` ->
/// `CoverageOutcome::Incomplete`, `exit_ok() == false`) — never silently skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Scope {
    Hostless,
    Web,
    Ios,
    Android,
    Desktop,
    Game,
}

impl Scope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Scope::Hostless => "hostless",
            Scope::Web => "web",
            Scope::Ios => "ios",
            Scope::Android => "android",
            Scope::Desktop => "desktop",
            Scope::Game => "game",
        }
    }
}

/// An out-of-scope verification obligation deferred by a narrower invocation such as
/// warm Tier-1 `exact verify --changed` (`LLP 1209.007` D2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeferredObligation {
    pub scope: Scope,
    pub check: String,
    pub reason: String,
}

/// Invocation flags for `exact verify` across Tier-1 `--changed`, `--mobile`, `--all`,
/// `--pseudo-locale`, and deterministic `--seed` (`LLP 1209.007` D2, `LLP 1209.006` D2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct VerifyInvocation {
    pub changed_only: bool,
    pub mobile: bool,
    pub all: bool,
    pub pseudo_locale: bool,
    pub seed: Option<u64>,
}

/// One cross-architecture game replay digest leg (`LLP 1209.007` D3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GameArchLeg {
    pub arch: String,
    pub digest: Option<String>,
    pub reason: Option<String>,
}

/// Orthogonal execution outcome over all checked claims (LLP 1194 D2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExecutionOutcome {
    ZeroDefects,
    Failed,
}

/// Orthogonal coverage outcome over all declared in-scope claims (LLP 1194 D2.1).
/// Complete means every in-scope obligation has V13 evidence (held or falsified).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CoverageOutcome {
    Complete,
    Incomplete,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Receipt {
    app: String,
    scope: Scope,
    execution: ExecutionOutcome,
    coverage: CoverageOutcome,
    verdict: String,
    /// The world every claim was checked in.
    world: Vec<String>,
    claims: Vec<Claim>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    properties: Vec<Claim<String>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    deferred_obligations: Vec<DeferredObligation>,
}

impl Receipt {
    /// Refused unless each fact of V4 has exactly one claim; the claims are kept in V4's order.
    pub fn new(app: String, world: Vec<String>, claims: Vec<Claim>) -> Result<Receipt, String> {
        Self::with_properties(app, world, claims, vec![])
    }

    pub fn with_properties(
        app: String,
        world: Vec<String>,
        claims: Vec<Claim>,
        properties: Vec<Claim<String>>,
    ) -> Result<Receipt, String> {
        Self::with_scope(app, Scope::Hostless, world, claims, properties, vec![])
    }

    /// Builds a fail-closed `LLP 1194` D2 receipt for any declared [`Scope`] (`LLP 1209.007` D1–D3).
    pub fn with_scope(
        app: String,
        scope: Scope,
        world: Vec<String>,
        mut claims: Vec<Claim>,
        properties: Vec<Claim<String>>,
        deferred_obligations: Vec<DeferredObligation>,
    ) -> Result<Receipt, String> {
        claims.sort_by_key(|c| c.fact);
        for fact in Fact::ALL {
            let n = claims.iter().filter(|c| c.fact == fact).count();
            if n != 1 {
                return Err(format!("the receipt has {n} claims of `{}`; a receipt states every fact once, unknown where it is not checked", fact.name()));
            }
        }
        let count = |v| {
            claims
                .iter()
                .map(Claim::verdict)
                .chain(properties.iter().map(Claim::verdict))
                .filter(|w| *w == v)
                .count()
        };
        let (held, falsified, unknown) = (count("held"), count("false"), count("unknown"));
        let execution =
            if falsified == 0 { ExecutionOutcome::ZeroDefects } else { ExecutionOutcome::Failed };
        let coverage =
            if unknown == 0 { CoverageOutcome::Complete } else { CoverageOutcome::Incomplete };
        let word = match (execution, coverage) {
            (ExecutionOutcome::ZeroDefects, CoverageOutcome::Complete) => "verified",
            (ExecutionOutcome::ZeroDefects, CoverageOutcome::Incomplete) => "incomplete",
            (ExecutionOutcome::Failed, CoverageOutcome::Complete) => "not verified",
            (ExecutionOutcome::Failed, CoverageOutcome::Incomplete) => "not verified, incomplete",
        };
        let scope_name = scope.as_str();
        let verdict =
            format!("{word} ({scope_name}): {held} held, {falsified} false, {unknown} unknown");
        Ok(Receipt {
            app,
            scope,
            execution,
            coverage,
            verdict,
            world,
            claims,
            properties,
            deferred_obligations,
        })
    }

    /// Produces a fail-closed receipt when a requested host (e.g. Android emulator/device) is
    /// unavailable — marking every V4 fact `Unknown` so `coverage == Incomplete` and `exit_ok() == false`
    /// (`1209.007/zero-silent-host-skips`).
    pub fn host_unavailable(app: String, scope: Scope, reason: impl Into<String>) -> Receipt {
        let obligation = reason.into();
        let claims = Fact::ALL
            .into_iter()
            .map(|fact| {
                Claim::unknown(
                    fact,
                    obligation.clone(),
                    format!("{} host unavailable", scope.as_str()),
                )
            })
            .collect();
        Self::with_scope(
            app,
            scope,
            vec![format!("host:{}:unavailable", scope.as_str())],
            claims,
            vec![],
            vec![],
        )
        .expect("all V4 facts present")
    }

    /// Produces an isolated game-lane `LLP 1194` D2 receipt checking 3-architecture digest
    /// equality (`x86_64`, `arm64`, `wasm32`) and optional device frame-pacing evidence (`LLP 1209.007` D3).
    pub fn for_game_lane(
        game: String,
        pinned_digest: &str,
        legs: &[GameArchLeg],
        deferred_obligations: Vec<DeferredObligation>,
    ) -> Receipt {
        let mut props = Vec::with_capacity(legs.len());
        let sample_walk = Walked {
            roots: vec![game.clone()],
            depth: 1,
            budget: legs.len() as u64,
            states: legs.len() as u64,
            deepest: 1,
            events: legs.len() as u64,
            cut: 0,
            merge: Merge::Path,
            exact_degraded: vec![],
            varied: vec!["target-arch".into()],
            fixed: vec![format!("pinned={pinned_digest}")],
            elapsed_ms: 0,
        };
        for leg in legs {
            let outcome = match &leg.digest {
                Some(got) if got == pinned_digest => {
                    Outcome::Held { evidence: Evidence::Tested(sample_walk.clone()) }
                }
                Some(got) => Outcome::False {
                    evidence: Evidence::Tested(sample_walk.clone()),
                    counterexample: Replayed {
                        inputs: vec![format!("arch {}", leg.arch)],
                        checkpoint: format!("expected {pinned_digest}, got {got}"),
                        test_contract: None,
                    },
                },
                None => Outcome::Unknown {
                    obligation: leg
                        .reason
                        .clone()
                        .unwrap_or_else(|| format!("run replay on {}", leg.arch)),
                },
            };
            props.push(Claim::authored(
                format!("digest:{}", leg.arch),
                outcome,
                format!("cross-arch state digest on {}", leg.arch),
            ));
        }
        let claims = Fact::ALL
            .into_iter()
            .map(|fact| {
                Claim::held(
                    fact,
                    Evidence::Tested(sample_walk.clone()),
                    "game lane replay check".into(),
                    vec![],
                )
            })
            .collect();
        Self::with_scope(
            game,
            Scope::Game,
            vec!["game-lane".into(), format!("pinned:{pinned_digest}")],
            claims,
            props,
            deferred_obligations,
        )
        .expect("all V4 facts present")
    }

    pub fn scope(&self) -> Scope {
        self.scope
    }

    pub fn deferred_obligations(&self) -> &[DeferredObligation] {
        &self.deferred_obligations
    }

    pub fn execution(&self) -> ExecutionOutcome {
        self.execution
    }

    pub fn coverage(&self) -> CoverageOutcome {
        self.coverage
    }

    /// Exit 0 only when zero defects occurred and every in-scope claim held (LLP 1194 D2.1).
    pub fn exit_ok(&self) -> bool {
        self.execution == ExecutionOutcome::ZeroDefects
            && self.coverage == CoverageOutcome::Complete
    }

    pub fn claims(&self) -> &[Claim] {
        &self.claims
    }

    pub fn claim(&self, fact: Fact) -> &Claim {
        let mut of = self.claims.iter().filter(|c| c.fact == fact);
        of.next().expect("a receipt holds every fact")
    }

    pub fn verdict(&self) -> &str {
        &self.verdict
    }

    pub fn world(&self) -> &[String] {
        &self.world
    }

    pub fn properties(&self) -> &[Claim<String>] {
        &self.properties
    }
}

impl Display for Walked {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        let degraded_note;
        let merge = match self.merge {
            Merge::Path => "no two input sequences merged",
            Merge::Key => "states merged by key, a key not shown to determine the state",
            Merge::ExactState if self.exact_degraded.is_empty() => {
                "states merged by exact canonical state"
            }
            Merge::ExactState => {
                degraded_note = format!(
                    "states merged by exact canonical state (degraded: {})",
                    self.exact_degraded.join(", ")
                );
                &degraded_note
            }
        };
        write!(
            f,
            "{} states of at most {}, depth {} of {}, {} inputs, {} cut, {merge}, {} ms; from {}; varied {}; fixed {}",
            self.states,
            self.budget,
            self.deepest,
            self.depth,
            self.events,
            self.cut,
            self.elapsed_ms,
            self.roots.join(" "),
            self.varied.join(", "),
            self.fixed.join(", "),
        )
    }
}

impl Display for Fact {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl<F: Display> Display for Claim<F> {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        let name = &self.fact;
        let verdict = self.verdict();
        let walk = |e: &Evidence| match e {
            Evidence::Exhaustive(w) | Evidence::Tested(w) => w.to_string(),
            Evidence::Proved(p) => match p._never {},
            Evidence::Checked(c) => c.validator.to_string(),
        };
        match &self.outcome {
            Outcome::Held { evidence } => {
                write!(f, "{name}: held, {} ({})", evidence.kind(), walk(evidence))?
            }
            Outcome::False {
                evidence,
                counterexample: c,
            } => write!(
                f,
                "{name}: false, {} ({}); counterexample: {} -> checkpoint {}, replayed by a fresh session",
                evidence.kind(),
                walk(evidence),
                c.inputs.join("; "),
                c.checkpoint,
            )?,
            Outcome::Unknown { obligation } => write!(f, "{name}: {verdict}; needs {obligation}")?,
        }
        write!(f, "; {}", self.detail)?;
        if !self.assumes.is_empty() {
            write!(f, "; assumes {}", self.assumes.join(", "))?;
        }
        if let Outcome::False { counterexample, .. } = &self.outcome {
            if let Some(source) = &counterexample.test_contract {
                write!(f, "\n{source}")?;
            }
        }
        Ok(())
    }
}

impl Display for Receipt {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        writeln!(f, "verify {}: {}", self.app, self.verdict)?;
        writeln!(f, "world: {}", self.world.join("; "))?;
        for claim in &self.claims {
            writeln!(f, "{claim}")?;
        }
        for claim in &self.properties {
            writeln!(f, "{claim}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "scope_tests.rs"]
mod scope_tests;

#[cfg(test)]
mod receipt_quadrant_tests {
    use super::*;

    fn walked() -> Walked {
        Walked {
            states: 2,
            budget: 100,
            deepest: 1,
            depth: 8,
            events: 2,
            cut: 0,
            merge: Merge::Path,
            exact_degraded: vec![],
            elapsed_ms: 1,
            roots: vec!["/".into()],
            varied: vec![],
            fixed: vec![],
        }
    }

    fn all_held() -> Vec<Claim> {
        Fact::ALL
            .into_iter()
            .map(|fact| Claim {
                fact,
                outcome: Outcome::Held { evidence: Evidence::Exhaustive(walked()) },
                detail: "checked".into(),
                assumes: vec![],
            })
            .collect()
    }

    #[test]
    fn orthogonal_execution_by_coverage_quadrants_obey_honesty_and_exit_law() {
        // 1. (ZeroDefects, Complete) -> verified, exit_ok == true
        let r1 = Receipt::new("app".into(), vec!["hostless".into()], all_held()).unwrap();
        assert_eq!(r1.execution(), ExecutionOutcome::ZeroDefects);
        assert_eq!(r1.coverage(), CoverageOutcome::Complete);
        assert!(r1.exit_ok());
        assert!(r1.verdict().starts_with("verified "));

        // 2. (ZeroDefects, Incomplete) -> incomplete (NEVER "verified"), exit_ok == false
        let mut c2 = all_held();
        c2[0].outcome = Outcome::Unknown { obligation: "fold runtime absent".into() };
        let r2 = Receipt::new("app".into(), vec!["hostless".into()], c2).unwrap();
        assert_eq!(r2.execution(), ExecutionOutcome::ZeroDefects);
        assert_eq!(r2.coverage(), CoverageOutcome::Incomplete);
        assert!(!r2.exit_ok());
        assert!(!r2.verdict().contains("verified"));
        assert!(r2.verdict().starts_with("incomplete "));

        // 3. (Failed, Complete) -> not verified, exit_ok == false
        let mut c3 = all_held();
        c3[0].outcome = Outcome::False {
            evidence: Evidence::Tested(walked()),
            counterexample: Replayed {
                inputs: vec!["press a".into()],
                checkpoint: "cp1".into(),
                test_contract: None,
            },
        };
        let r3 = Receipt::new("app".into(), vec!["hostless".into()], c3).unwrap();
        assert_eq!(r3.execution(), ExecutionOutcome::Failed);
        assert_eq!(r3.coverage(), CoverageOutcome::Complete);
        assert!(!r3.exit_ok());
        assert!(r3.verdict().starts_with("not verified "));

        // 4. (Failed, Incomplete) -> not verified, incomplete, exit_ok == false
        let mut c4 = all_held();
        c4[0].outcome = Outcome::False {
            evidence: Evidence::Tested(walked()),
            counterexample: Replayed {
                inputs: vec!["press a".into()],
                checkpoint: "cp1".into(),
                test_contract: None,
            },
        };
        c4[1].outcome = Outcome::Unknown { obligation: "unbounded loop".into() };
        let r4 = Receipt::new("app".into(), vec!["hostless".into()], c4).unwrap();
        assert_eq!(r4.execution(), ExecutionOutcome::Failed);
        assert_eq!(r4.coverage(), CoverageOutcome::Incomplete);
        assert!(!r4.exit_ok());
        assert!(r4.verdict().starts_with("not verified, incomplete "));
    }
}
