use super::{values::Remedy, Bound, Input, Pass, Site, SiteBound, Visits};
use crate::{LowerError, Sites};
use contract_syntax::Span;
use contract_types::Checked;
use exact_plan::{Plan, RegionKind};
use std::collections::{HashMap, HashSet};

const INCOMPLETE_REMEDY: &str = " This is a fault in the analysis, not in the app. Report this diagnostic with its source location.";

/// Format diagnostics for an admitted plan that has no source map.
pub fn plan_warnings(plan: &Plan) -> Vec<LowerError> {
    let mut warnings = Vec::new();
    append_for(plan, None, None, &mut warnings);
    warnings
}

/// Place list-step diagnostics on the source of the admitted plan.
pub fn plan_warnings_mapped(plan: &Plan, mapped: &Sites) -> Vec<LowerError> {
    let mut warnings = Vec::new();
    append_for(plan, None, Some(mapped), &mut warnings);
    warnings
}

pub(crate) fn append(
    result: &Result<(Plan, Option<Sites>), Vec<LowerError>>,
    checked: &Checked<'_>,
    warnings: &mut Vec<LowerError>,
) {
    if let Ok((plan, mapped)) = result {
        append_for(plan, Some(checked), mapped.as_ref(), warnings);
    }
}

fn append_for(
    plan: &Plan,
    checked: Option<&Checked<'_>>,
    mapped: Option<&Sites>,
    warnings: &mut Vec<LowerError>,
) {
    let (estimates, mut visits) = Pass::new(plan).run();
    format_for(
        plan,
        (checked, mapped),
        estimates,
        false,
        |_, warning| warnings.push(warning),
        &mut visits,
        #[cfg(test)]
        super::tests::Seed::None,
    );
}

pub(super) fn format_for(
    plan: &Plan,
    (checked, mapped): (Option<&Checked<'_>>, Option<&Sites>),
    estimates: Vec<SiteBound>,
    report_rows: bool,
    mut warn: impl FnMut(Site, LowerError),
    visits: &mut Visits,
    #[cfg(test)] seed: super::tests::Seed,
) {
    let mut names = Names::default();
    let mut row_findings = HashSet::new();
    let mut step_findings = HashSet::new();
    for estimate in estimates {
        visits.count(1);
        let unbounded_steps = !estimate.holds_for_all_admitted_values();
        let rows = report_rows && unbounded_rows(plan, &estimate);
        #[cfg(test)]
        let rows = rows && !matches!(seed, super::tests::Seed::OmitRenderRows);
        if !unbounded_steps && !rows {
            continue;
        }
        let (site, span) = name(plan, checked, mapped, estimate.site);
        let mut emit = |id, message: String, visits: &mut Visits| {
            visits.count(message.len());
            warn(estimate.site, LowerError { id, span, message });
        };
        if unbounded_steps {
            let analysis = match estimate.steps {
                Bound::FromInput(input) => analysis_note(input),
                _ => None,
            };
            let mut incomplete =
                matches!(estimate.steps, Bound::FromInput(Input::AnalysisIncomplete));
            let mut message = match &estimate.steps {
                _ if analysis.is_some() => {
                    format!("{} while checking {site}.", analysis.unwrap())
                }
                Bound::AtMost(u64::MAX) => format!(
                    "The upper bound for {site} exceeds 65,536 list steps."
                ),
                Bound::AtMost(n) => format!(
                    "{site} has an upper bound of {n} list steps in one evaluation. The limit is 65,536."
                ),
                bound => {
                    let (inputs, contains_incomplete) =
                        names.read(plan, bound, visits, #[cfg(test)] seed);
                    incomplete = contains_incomplete;
                    match bound {
                        Bound::FromInput(_) => format!(
                            "{inputs} can change the list-step work in {site}. The compiler cannot establish that it stays within 65,536 steps."
                        ),
                        _ => format!(
                            "Work in {site} depends on these inputs ({inputs}). The compiler cannot establish that it stays within 65,536 steps."
                        ),
                    }
                }
            };
            let limit_edit = match estimate.steps {
                Bound::FromInput(Input::AnalysisSnapshotLimit) => Some(
                    " Evaluate the nested conditional in a local before constructing the expression that holds it",
                ),
                Bound::FromInput(Input::AnalysisCallbackLimit) => {
                    Some(" Move a nested callback into a separate evaluation")
                }
                _ => None,
            };
            if let Some(edit) = limit_edit {
                message.push_str(edit);
                message.push_str(", then rebuild: what the limit hid is reported next.");
            } else if analysis.is_none() {
                remedies(&mut message, estimate.remedies);
                if estimate.remedies.contains(Remedy::List)
                    && bound_has_state_input(&estimate.steps)
                {
                    message.push_str(
                        " Or declare a bounded list type on the state slot, for example `state items: Item[256] = ...`.",
                    );
                }
            }
            if incomplete {
                message.push_str(INCOMPLETE_REMEDY);
            }
            let at_render = matches!(
                estimate.site,
                Site::RenderNode(_) | Site::RenderRegion(_) | Site::Handler(..)
            );
            if !at_render
                || mapped.is_none()
                || span.line == 0
                || step_findings.insert((span, message.clone()))
            {
                emit("lower-termination-bound", message, visits);
            }
        }
        if rows {
            let inputs = match &estimate.instances {
                Bound::FromInput(input) => vec![*input],
                Bound::FromInputs(inputs) => inputs.values_counted(visits),
                Bound::AtMost(_) => Vec::new(),
            };
            if inputs.is_empty() {
                let mut message = format!("The upper bound for instances of {site} exceeds the compiler's counting range.");
                message
                    .push_str(" Cap the current and enclosing loop subjects with `.slice(0, 1)`.");
                if span.line == 0 || row_findings.insert((span, message.clone())) {
                    emit("unbounded-render-rows", message, visits);
                }
            }
            for input in inputs {
                let name = Names::input(&mut names.inputs, plan, input, visits);
                if span.line != 0 && !row_findings.insert((span, name.to_owned())) {
                    continue;
                }
                let mut message = format!(
                    "The compiler cannot bound the instances of {site} from this input ({name})."
                );
                if input == Input::AnalysisIncomplete {
                    message.push_str(INCOMPLETE_REMEDY);
                } else if input == Input::RouteStack {
                    message.push_str(" Each visit can render a separate row, even when visits share a route. A fixed bound requires a limit on how many visits the view can render.");
                } else if analysis_note(input).is_none() {
                    message.push_str(
                        " Cap the unbounded subjects of this loop and its enclosing loops.",
                    );
                    remedies(&mut message, estimate.row_remedies);
                }
                emit("unbounded-render-rows", message, visits);
            }
        }
    }
}

fn remedies(message: &mut String, remedies: super::Remedies) {
    let suggestions = [
        (
            Remedy::Range,
            " Cap a range count with `range(min(count, 1))`.",
        ),
        (
            Remedy::Split,
            " Cap text before splitting with `text.slice(0, 1).split(separator)`.",
        ),
        (
            Remedy::Flat,
            " Before flattening, cap the outer list and each inner list with `lists.slice(0, 1).map(items => items.slice(0, 1)).flat()`.",
        ),
        (
            Remedy::List,
            " Cap each list before iterating, for example `items.slice(0, 1)`.",
        ),
    ];
    let caps = suggestions
        .into_iter()
        .filter(|(remedy, _)| remedies.contains(*remedy));
    if caps.clone().count() > 1 {
        message.push_str(" Apply these caps together.");
    }
    for (_, suggestion) in caps {
        message.push_str(suggestion);
    }
}

fn bound_has_state_input(bound: &Bound) -> bool {
    let is_state = |input: &Input| {
        matches!(
            input,
            Input::Slot(_)
                | Input::CarriedState(_)
                | Input::PersistedState(_)
                | Input::LateState(_)
        )
    };
    match bound {
        Bound::FromInput(input) => is_state(input),
        Bound::FromInputs(inputs) => {
            let mut v = Visits::default();
            inputs.values_counted(&mut v).iter().any(is_state)
        }
        Bound::AtMost(_) => false,
    }
}

pub(super) fn unbounded_rows(plan: &Plan, estimate: &SiteBound) -> bool {
    matches!(estimate.site, Site::RenderRegion(id) if plan.region(id).kind == RegionKind::Each)
        && !matches!(estimate.instances, Bound::AtMost(n) if n < u64::MAX)
}

#[derive(Default)]
struct Names {
    inputs: HashMap<Input, String>,
    causes: HashMap<usize, (String, bool)>,
}

impl Names {
    fn read(
        &mut self,
        plan: &Plan,
        bound: &Bound,
        visits: &mut Visits,
        #[cfg(test)] seed: super::tests::Seed,
    ) -> (&str, bool) {
        match bound {
            Bound::FromInput(input) => (
                Self::input(&mut self.inputs, plan, *input, visits),
                *input == Input::AnalysisIncomplete,
            ),
            Bound::FromInputs(inputs) => {
                let root = inputs.root();
                #[cfg(test)]
                if matches!(seed, super::tests::Seed::ReformatNames) {
                    self.causes.remove(&root);
                }
                let (names, incomplete) = self.causes.entry(root).or_insert_with(|| {
                    let mut names = String::new();
                    let mut incomplete = false;
                    for input in inputs.values_counted(visits) {
                        if !names.is_empty() {
                            names.push_str(", ");
                        }
                        incomplete |= input == Input::AnalysisIncomplete;
                        names.push_str(Self::input(&mut self.inputs, plan, input, visits));
                    }
                    visits.count(names.len());
                    (names, incomplete)
                });
                (names, *incomplete)
            }
            Bound::AtMost(_) => unreachable!("a numeric bound has no named inputs"),
        }
    }

    fn input<'a>(
        inputs: &'a mut HashMap<Input, String>,
        plan: &Plan,
        input: Input,
        visits: &mut Visits,
    ) -> &'a str {
        inputs.entry(input).or_insert_with(|| {
            let text = format_input(plan, input);
            visits.count(1 + text.len());
            text
        })
    }
}

fn name(
    plan: &Plan,
    checked: Option<&Checked<'_>>,
    mapped: Option<&Sites>,
    site: Site,
) -> (String, Span) {
    let root = checked.map(|c| &c.expanded.root);
    let (name, span) = match site {
        Site::Action(id) => (
            format!("action `{}`", plan.str(plan.action(id).name)),
            mapped
                .and_then(|m| m.actions.get(id.0 as usize).map(|a| a.span))
                .or_else(|| {
                    root.and_then(|r| r.actions.get(id.0 as usize))
                        .map(|a| a.span)
                }),
        ),
        Site::Derive(id) => (
            format!("derive `{}`", plan.str(plan.derive(id).name)),
            mapped
                .and_then(|m| m.derives.get(id.0 as usize).map(|d| d.span))
                .or_else(|| {
                    root.and_then(|r| r.derives.get(id.0 as usize))
                        .map(|d| d.span)
                }),
        ),
        Site::State(id) => (
            format!("initializer of state `{}`", plan.str(plan.slot(id).name)),
            mapped
                .and_then(|m| m.slots.get(id.0 as usize).map(|s| s.span))
                .or_else(|| {
                    root.and_then(|r| r.states.get(id.0 as usize))
                        .map(|s| s.span)
                }),
        ),
        Site::Handler(node, id) => (
            format!("handler `{}`", plan.handler(id).event.name()),
            mapped.and_then(|m| m.nodes.get(node.0 as usize).map(|n| n.span)),
        ),
        Site::Timer(id) => (
            format!("timer `{}`", plan.str(plan.timer(id).name)),
            mapped
                .and_then(|m| m.timers.get(id.0 as usize).copied())
                .or_else(|| {
                    root.and_then(|r| r.tasks.get(id.0 as usize))
                        .map(|t| t.span)
                }),
        ),
        Site::Sequence(id) => (
            format!("sequence `{}`", plan.str(plan.sequence(id).name)),
            mapped
                .and_then(|m| m.sequences.get(id.0 as usize).copied())
                .or_else(|| {
                    root.and_then(|r| r.sequences.get(id.0 as usize))
                        .map(|q| q.span)
                }),
        ),
        Site::Resource(id) => (
            format!("resource `{}`", plan.str(plan.resource(id).name)),
            mapped
                .and_then(|m| m.resources.get(id.0 as usize).map(|r| r.span))
                .or_else(|| {
                    root.and_then(|r| r.resources.get(id.0 as usize))
                        .map(|r| r.span)
                }),
        ),
        Site::RenderRegion(id) => (
            match plan.region(id).kind {
                RegionKind::Each => "render loop".into(),
                RegionKind::When => "render condition".into(),
                RegionKind::Match => "render match".into(),
            },
            mapped.and_then(|m| m.region_spans.get(id.0 as usize).map(|s| s.0)),
        ),
        Site::RenderNode(id) => (
            "render node".into(),
            mapped.and_then(|m| m.nodes.get(id.0 as usize).map(|n| n.span)),
        ),
    };
    let name = if plan.snapshot_entry.is_empty() {
        name
    } else {
        format!("{name} in entry `{}`", plan.snapshot_entry)
    };
    (
        name,
        span.or_else(|| root.map(|r| r.span)).unwrap_or_default(),
    )
}

fn format_input(plan: &Plan, input: Input) -> String {
    match input {
        Input::Reply(id) => format!("The reply to `{}`", plan.str(plan.resource(id).name)),
        Input::Mutation(id) => format!(
            "The mutation reply to `{}`",
            plan.str(plan.mutation(id).name)
        ),
        Input::Slot(id) => format!("State `{}`", plan.str(plan.slot(id).name)),
        Input::Snapshot(id) => format!("Snapshot input `{}`", plan.str(plan.slot(id).name)),
        Input::PersistedState(id) => format!("Restored state `{}`", plan.str(plan.slot(id).name)),
        Input::CarriedState(id) => format!("Carried state `{}`", plan.str(plan.slot(id).name)),
        Input::LateState(id) => format!("Late state `{}`", plan.str(plan.slot(id).name)),
        Input::Locale(id) => format!("The host locale `{}`", plan.str(plan.slot(id).name)),
        Input::Parameter(id, index) => {
            let row = plan.action(id);
            let action = plan.str(row.name);
            match row.params.iter().nth(usize::from(index)) {
                Some(param) => format!(
                    "Input `{}` to action `{action}`",
                    plan.str(plan.param(param).name)
                ),
                None => format!("Input {} to action `{action}`", u32::from(index) + 1),
            }
        }
        Input::Route => "The URL or navigation state".into(),
        Input::RouteStack => "The number of retained navigation visits".into(),
        Input::RouteParameter(Some(key)) => format!("The route parameter `{}`", plan.str(key)),
        Input::RouteParameter(None) => "A route parameter".into(),
        Input::Query(Some(key)) => format!("The URL query parameter `{}`", plan.str(key)),
        Input::Query(None) => "The URL query".into(),
        Input::Clock => "The clock".into(),
        Input::Geometry => "The presented view's geometry".into(),
        Input::SharedFiles => "Files shared with the app".into(),
        Input::Row(Some(region)) => format!("The item or index from render region {}", region.0),
        Input::Row(None) => "The enclosing render row's item or index".into(),
        Input::AnalysisSnapshotLimit | Input::AnalysisCallbackLimit | Input::AnalysisIncomplete => {
            analysis_note(input).unwrap().into()
        }
        Input::PlanValue => "A value computed by the plan".into(),
    }
}

fn analysis_note(input: Input) -> Option<&'static str> {
    match input {
        Input::AnalysisSnapshotLimit => {
            Some("The analysis reached its 256-value branch snapshot limit")
        }
        Input::AnalysisCallbackLimit => Some("The analysis reached its callback nesting limit"),
        Input::AnalysisIncomplete => Some("The analysis could not interpret 1 affected body site"),
        _ => None,
    }
}
