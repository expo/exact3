//! Per-document managed control needs and provenance reporting (`control_needs`).
use super::{admission, readonly};
use crate::plan::Plan;
use crate::projection::{
    nodes::{bound_value, reads_control},
    props,
};
use exact_kernel_style::{NodeType, PropId};
use exact_plan::EventKind::Change;
use std::{collections::BTreeSet, path::Path};

#[derive(Default, serde::Serialize)]
pub(crate) struct ControlSource {
    pub site: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<&'static str>,
}

#[derive(Default, serde::Serialize)]
pub(crate) struct Needs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) early_input: Option<admission::Decision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) early_input_source: Option<exact_diag::Range>,
    controls: Vec<(usize, Vec<&'static str>)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) control_sources: Vec<ControlSource>,
    pub(crate) union: BTreeSet<&'static str>,
}

impl Needs {
    pub(crate) fn readonly_sites(&self) -> impl Iterator<Item = usize> + '_ {
        self.controls
            .iter()
            .filter_map(|(site, parts)| parts.contains(&"readonly").then_some(*site))
    }
}

pub(crate) fn readonly_diagnostic(
    site: usize,
    map: &contract::SourceMap,
    app: &Path,
) -> exact_diag::Diagnostic {
    let id = exact_diag::Id {
        name: "web.control-readonly",
        class: exact_diag::Class::Finding,
        severity: exact_diag::Severity::Warning,
        title: "An unread text field is readonly",
    };
    let mut finding = exact_diag::Diagnostic::new(
        id,
        "This bound text field defaults to readonly. To allow edits, add a reader or set readonly=false.",
    );
    finding.range = crate::provenance::range(map, site, app).ok();
    finding
}

pub(super) fn editable(plan: &Plan, site: usize) -> bool {
    props::binding(plan, site, PropId::Editable).is_some_and(|binding| {
        crate::expr::lower(plan, binding.expr, &Default::default()).as_deref() != Ok("false")
    })
}

/// Model parts selected by each managed control and their per-document union.
pub(crate) fn needs(plan: &Plan, map: &contract::SourceMap, app: &Path) -> Needs {
    let turns = crate::projection::nodes::turns(plan);
    let verdict = admission::for_plan(plan);
    let mut needs = Needs {
        early_input: (plan.router.is_some() || verdict.interactive).then_some(verdict.decision),
        early_input_source: verdict.location(plan, map, app),
        ..Needs::default()
    };
    for (site, node) in plan.nodes.iter().enumerate() {
        if !crate::regions::included(plan, node.parent, node.arm) {
            continue;
        }
        let text = node.node_type == NodeType::TextInput as u8;
        let kind = (node.node_type == NodeType::Control as u8)
            .then(|| props::literal(plan, site, PropId::Type))
            .flatten();
        let discrete = matches!(
            kind.as_deref(),
            Some("checkbox" | "range" | "select" | "switch")
        );
        if !text && !discrete {
            continue;
        }
        let bound = bound_value(plan, &node);
        let reader = reads_control(plan, &node);
        let mut events = node.handlers.iter().map(|id| plan.handler(id).event);
        let change = events.any(|event| event == Change);
        #[rustfmt::skip]
        let parts: Vec<_> = [
            ("cancel", change && matches!(kind.as_deref(), Some("range" | "select"))),
            ("composition", text && (reader || bound && editable(plan, site)) && turns),
            ("early", reader),
            ("hold", text && reader && turns),
            ("offer", change),
            ("readonly", readonly(plan, site, &node)),
            ("settle", !node.handlers.is_empty()),
            ("unread", bound && discrete && !reader),
            ("writer", bound && turns),
        ].into_iter().filter_map(|(name, selected)| selected.then_some(name)).collect();
        if !parts.is_empty() {
            needs.union.extend(parts.iter().copied());
            let tag = crate::projection::nodes::plan_element(plan, &node)
                .ok()
                .map(|(tag, _)| tag);
            let test_id = props::literal(plan, site, PropId::TestId);
            let source = crate::provenance::range(map, site, app)
                .ok()
                .map(|r| format!("{}:{}", r.file, r.line));
            needs.control_sources.push(ControlSource {
                site,
                tag,
                test_id,
                source,
                parts: parts.clone(),
            });
            needs.controls.push((site, parts));
        }
    }
    needs
}
