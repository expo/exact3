//! Evidence for the facts of LLP 1172.024 V4.
use crate::replay::Reached;
use crate::walk::{Input, Walk};
use crate::{Options, Seed};
use exact_session_verify_api::{Claim, Counterexample, Evidence, Fact, Validation};
use std::path::Path;

/// A declared route: its name, the URL that opens it from launch, and its number in the
/// scene's entries (its position in the plan's routes table plus one).
pub struct Route {
    pub name: String,
    pub url: String,
    pub number: u32,
}

/// The value each route parameter takes: the walk does not vary data.
pub const PARAMETER: &str = "1";
/// A URL no route declares, which opens the not-found route.
pub const UNMATCHED: &str = "/no-declared-route";

/// Replays a path in a fresh session; when the flag is set, its last input must end it.
pub type Replay<'a> = &'a dyn Fn(&[Input], bool) -> Result<Reached, String>;
/// A state: the inputs that reach it and its key.
type At<'a> = (&'a [Input], u64);

/// Makes a false claim at a state, or an unknown one when its counterexample does not replay.
struct Refute<'a> {
    walk: &'a Walk,
    replay: Replay<'a>,
    misplaced: bool,
}

const RUNNER: &str =
    "the hostless engine's runner is the one a host runs (LLP 1172.024 §1.2 item 3)";

pub fn claims(
    walk: &Walk,
    routes: &[Route],
    replay: Replay,
    options: &Options,
    outcomes: [Claim; 3],
) -> Vec<Claim> {
    let seeded = |s| options.seed == Some(s);
    let misplaced = seeded(Seed::Misplaced);
    let refute = Refute { walk, replay, misplaced };
    let mut claims = vec![
        no_runtime_error(walk, &refute),
        controls(walk, &refute),
        reachability(walk, routes, &refute),
    ];
    claims.extend(outcomes);
    let mut claims: Vec<_> =
        claims.into_iter().map(|claim| claim.assuming(&walk.scene_limits)).collect();
    if seeded(Seed::OmitsFact) {
        claims.retain(|claim| claim.fact() != Fact::SingleResults);
    }
    claims
}

pub fn termination(mut checked: contract::AppTermination, app: &Path, seed: Option<Seed>) -> Claim {
    let limit = exact_engine_api::host_seams::vm::MAX_LIST_STEPS;
    let meter = format!("{},{:03}", limit / 1000, limit % 1000);
    if seed == Some(Seed::TerminationDropsWarning) {
        checked.entries[0].report.warnings.pop();
    }
    let mut by_kind = std::collections::BTreeMap::new();
    let mut warnings = checked.refused;
    let mut total = contract::Termination::default();
    let mut coverage_lines = Vec::new();
    let app = app.canonicalize().unwrap_or_else(|_| app.to_path_buf());
    for entry in checked.entries {
        *by_kind.entry(entry.kind).or_insert(0usize) += 1;
        let report = entry.report;
        total.render_loops += report.render_loops;
        total.max_render_rows = total.max_render_rows.max(report.max_render_rows);
        total.list_loops += report.list_loops;
        total.list_sites += report.list_sites;
        total.max_list_steps = total.max_list_steps.max(report.max_list_steps);
        total.declared_maxima += report.declared_maxima;
        let owner = if entry.kind == "main" {
            "main entry `app`".to_owned()
        } else {
            format!("{} `{}`", entry.kind, entry.name)
        };
        let mut counts = Vec::new();
        for (kind, visited, expected) in report.coverage.rows() {
            counts.push(format!("{kind} {visited}/{expected}"));
            if visited != expected {
                warnings.push(format!(
                    "{}: {owner}: Incomplete analysis of {kind} ({visited} of {expected} visited). This is a fault in the analysis, not in the app. Report this coverage mismatch with the entry and counts.",
                    entry.source,
                ));
            }
        }
        coverage_lines.push(format!("{owner}: {}", counts.join(", ")));
        for diagnostic in report.warnings {
            let file = diagnostic.file.as_deref().unwrap_or(Path::new(&entry.source));
            let file = file.strip_prefix(&app).unwrap_or(file).display();
            let span = diagnostic.span;
            let mut at = format!("{file}");
            if span.line != 0 {
                at.push_str(&format!(":{span}"));
            }
            warnings.push(format!("{at}: {owner}: {}", diagnostic.message));
        }
    }
    let coverage =
        by_kind.into_iter().map(|(kind, n)| format!("{n} {kind}")).collect::<Vec<_>>().join(", ");
    let coverage = format!(
        "Entries checked by kind ({coverage}). Bodies visited / in plan:\n{}",
        coverage_lines.join("\n")
    );
    if !warnings.is_empty() {
        return Claim::unknown(
            Fact::Termination,
            warnings.join("\n"),
            format!("The runner refuses an evaluation that exceeds {meter} list steps. {coverage}"),
        );
    }
    let checked = total;
    let basis = if checked.declared_maxima == 0 {
        "Constants and inferred cardinalities supply the bounds.".into()
    } else {
        format!(
            "Bounds use constants and inferred cardinalities, including declared list maxima ({} across the plans).",
            checked.declared_maxima
        )
    };
    let detail = format!(
        "The compiler bounded {} render loops (up to {} instances of any loop per render) and {} list iteration instructions across {} list-step evaluation sites (up to {} steps per evaluation, within the runner's {meter}-step limit). {basis} {coverage}",
        checked.render_loops,
        checked.max_render_rows,
        checked.list_loops,
        checked.list_sites,
        checked.max_list_steps,
    );
    Claim::held(
        Fact::Termination,
        Evidence::Checked(Validation::termination()),
        detail,
        vec!["all values admitted by these plans (LLP 1172.024 V4)".into()],
    )
}

/// The evidence of the walk, and a false claim when its counterexample replays; when it
/// does not, the claim is unknown, naming why.
impl Refute<'_> {
    fn claim(&self, fact: Fact, at: At, detail: String, assumes: Vec<String>) -> Claim {
        self.refuted(fact, (at, false), detail, assumes)
    }

    /// When `panics`, the key is the state's before the last input, which ends the session.
    fn refuted(&self, fact: Fact, at: (At, bool), detail: String, assumes: Vec<String>) -> Claim {
        let (walk, replay) = (self.walk, self.replay);
        let ((path, key), panics) = at;
        let path = &path[..path.len() - self.misplaced as usize];
        let counterexample = Counterexample { inputs: path.iter().map(Input::to_string).collect() };
        let replayed = replay(path, panics)
            .and_then(|r| counterexample.replayed(key, r.key, r.checkpoint, r.inputs));
        match replayed {
            Ok(c) => Claim::refuted(fact, Evidence::of(walk.walked.clone()), c, detail, assumes),
            Err(why) => {
                Claim::unknown(fact, format!("a counterexample that replays ({why})"), detail)
            }
        }
    }
}

pub(crate) fn joined(path: &[Input]) -> String {
    path.iter().map(Input::to_string).collect::<Vec<_>>().join("; ")
}

/// Held when no input the walk tried panicked the engine; false at the first that did, its
/// inputs replayed by a fresh session whose engine panics at the last.
fn no_runtime_error(walk: &Walk, refute: &Refute) -> Claim {
    let assumes = vec![
        "a turn refused by name is not a runtime error: the closed list of refusals a source declares (LLP 1172.024 step 3) does not exist yet".into(),
        RUNNER.into(),
    ];
    let Some((path, message)) = walk.panicked.first() else {
        let mut detail = format!(
            "no input the walk tried panicked the engine ({} inputs over {} states)",
            walk.walked.events,
            walk.states.len()
        );
        if let Some((path, why)) = walk.declined.first() {
            let n = walk.declined.len();
            detail += &format!("; {n} were refused by name, first `{}`: {why}", joined(path));
        }
        return Claim::held(
            Fact::NoRuntimeError,
            Evidence::of(walk.walked.clone()),
            detail,
            assumes,
        );
    };
    let n = walk.panicked.len();
    let detail = format!(
        "the engine panicked on {n} input sequences, first on `{}`: {message}",
        joined(path)
    );
    let before = walk.states.iter().find(|s| s.path[..] == path[..path.len() - 1]);
    let Some(before) = before else {
        let obligation = "a counterexample that replays (the panic is at launch)".into();
        return Claim::unknown(Fact::NoRuntimeError, obligation, detail);
    };
    refute.refuted(Fact::NoRuntimeError, ((path, before.observed.key), true), detail, assumes)
}

fn controls(walk: &Walk, refute: &Refute) -> Claim {
    let assumes = vec![
        "the scene's names and roles are what each host's accessibility tree exposes (V8; not device-qualified)".into(),
        RUNNER.into(),
    ];
    let unnamed = walk.states.iter().find_map(|s| {
        let bad = s.observed.controls.iter();
        let bad = bad
            .filter(|c| c.name.trim().is_empty() || matches!(c.role.as_str(), "none" | "absent"));
        bad.map(|c| (s, c)).next()
    });
    let unread = walk.states.iter().find_map(|s| Some((s, s.observed.unread.as_ref()?)));
    if let (None, Some((state, why))) = (unnamed, unread) {
        let n = walk.states.iter().filter(|s| s.observed.unread.is_some()).count();
        let obligation =
            format!("a scene for every reached state ({why}, at {})", state.observed.url);
        let detail = format!("{n} of {} states have no scene the walk can read", walk.states.len());
        return Claim::unknown(Fact::Controls, obligation, detail);
    }
    let unread_n = walk.states.iter().filter(|s| s.observed.unread.is_some()).count();
    let unread_note = unread.map_or(String::new(), |(state, why)| {
        format!(
            "; {unread_n} of {} states have no scene the walk can read, first at {} ({why})",
            walk.states.len(),
            state.observed.url
        )
    });
    let Some((state, control)) = unnamed else {
        let n: usize = walk.states.iter().map(|s| s.observed.controls.len()).sum();
        let detail = format!("{n} controls across {} states each have a role and a non-empty name; the compiler refuses a control with no name it can see (LLP 1172.024 V11), so what the walk adds is each name bound to state, read in the states it reached", walk.states.len());
        return Claim::held(Fact::Controls, Evidence::of(walk.walked.clone()), detail, assumes);
    };
    let detail = format!(
        "node {} ({}) at {} has the name {:?}{unread_note}",
        control.node, control.role, state.observed.url, control.name
    );
    let at = (&state.path[..], state.observed.key);
    refute.claim(Fact::Controls, at, detail, assumes)
}

fn reachability(walk: &Walk, routes: &[Route], refute: &Refute) -> Claim {
    let assumes = vec![
        format!("each route parameter takes the value `{PARAMETER}`"),
        "the scene's entry at a state's URL names the route on top of the selected stack".into(),
        RUNNER.into(),
    ];
    let reached = |r: &Route| walk.states.iter().find(|s| s.observed.route == Some(r.number));
    let unreached: Vec<&Route> = routes.iter().filter(|r| reached(r).is_none()).collect();
    let Some(first) = unreached.first() else {
        let how = routes.iter().filter_map(|r| {
            let s = reached(r)?;
            let path = s.path.iter().map(Input::to_string).collect::<Vec<_>>();
            Some(format!("{} by `{}`", r.name, path.join("; ")))
        });
        let detail =
            format!("every declared route is reached: {}", how.collect::<Vec<_>>().join(", "));
        if !walk.scene_limits.is_empty() {
            return Claim::unknown(
                Fact::Reachability,
                "the active scene at every reached state".into(),
                detail,
            );
        }
        return Claim::held(Fact::Reachability, Evidence::of(walk.walked.clone()), detail, assumes);
    };
    let names = unreached.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ");
    let detail = format!("not reached from its URL or from launch within the bound: {names}");
    let landed = walk.states.iter().find(|s| s.path == [Input::Open(first.url.clone())]);
    let Some(state) = landed else {
        let refused = walk.refused.iter().find(|(u, _)| *u == first.url);
        let why = refused.map_or("it reached no state".into(), |(_, why)| why.clone());
        let obligation =
            format!("a counterexample that replays (opening `{}` is refused: {why})", first.url);
        return Claim::unknown(Fact::Reachability, obligation, detail);
    };
    // The route is read from the state's scene: one the walk cannot read names none.
    if let Some(why) = &state.observed.unread {
        let obligation = format!("a scene at `{}` the walk can read ({why})", first.url);
        return Claim::unknown(Fact::Reachability, obligation, detail);
    }
    let detail = format!(
        "{detail}; `{}` opens {} instead",
        first.url,
        state
            .observed
            .route
            .and_then(|n| routes.iter().find(|r| r.number == n))
            .map_or("no route", |r| r.name.as_str())
    );
    let at = (&state.path[..], state.observed.key);
    refute.claim(Fact::Reachability, at, detail, assumes)
}
