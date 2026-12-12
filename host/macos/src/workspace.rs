//! Manifest opt-ins for the native document workspace (LLP 1115.002).
use crate::MacosAppConfig;
use exact_plan::Plan;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceConfig {
    pub panes: Vec<String>,
    pub dividers: Vec<String>,
    pub rows: String,
    pub unsaved_indicator: Option<String>,
    pub document_field: String,
    pub document_title: String,
}

impl WorkspaceConfig {
    fn identifiers(&self) -> impl Iterator<Item = &String> {
        self.panes
            .iter()
            .chain(&self.dividers)
            .chain([&self.rows, &self.document_field, &self.document_title])
            .chain(&self.unsaved_indicator)
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.panes.len() < 2 || self.dividers.len() + 1 != self.panes.len() {
            return Err("host.macos.workspace needs two or more panes with one divider between adjacent panes".into());
        }
        let mut names = BTreeSet::new();
        for id in self.identifiers() {
            if id.trim().is_empty() || id.contains(char::is_control) || !names.insert(id) {
                return Err(
                    "host.macos.workspace must reference distinct, nonempty testId values".into(),
                );
            }
        }
        Ok(())
    }
}

impl MacosAppConfig {
    pub fn validate_workspace(&self, plan: &Plan) -> Result<(), String> {
        use exact_apple_tool::selection::literal_string;
        use exact_plan::BindingKind;
        use exact_schema::{NodeType, PropId};
        let Some(workspace) = &self.workspace else {
            return Ok(());
        };
        workspace.validate()?;
        let mut names = BTreeMap::new();
        for node in plan.nodes.iter() {
            let property = |prop: PropId| {
                node.bindings
                    .iter()
                    .map(|id| plan.binding(id))
                    .find(|b| b.kind == BindingKind::Prop && b.id == prop as u16)
                    .and_then(|b| literal_string(plan, b.expr))
            };
            if let Some(id) = property(PropId::TestId) {
                let kind = (NodeType::from_wire(node.node_type), property(PropId::Type));
                if names.insert(id, kind).is_some()
                    && workspace.identifiers().any(|name| name == id)
                {
                    return Err(format!(
                        "host.macos.workspace testId {id:?} occurs more than once"
                    ));
                }
            }
        }
        for id in workspace.identifiers() {
            let Some(&(kind, ty)) = names.get(id.as_str()) else {
                return Err(format!(
                    "host.macos.workspace references missing literal testId {id:?}"
                ));
            };
            let expected = if workspace.panes.contains(id) {
                Some((kind == Some(NodeType::View), "pane"))
            } else if workspace.dividers.contains(id) {
                Some((
                    kind == Some(NodeType::Control) && ty == Some("range"),
                    "range input",
                ))
            } else if *id == workspace.rows {
                Some((kind == Some(NodeType::ScrollView), "scroll"))
            } else if *id == workspace.document_field || *id == workspace.document_title {
                Some((
                    kind == Some(NodeType::TextInput) && ty != Some("password"),
                    "text field",
                ))
            } else {
                None
            };
            if let Some((false, description)) = expected {
                return Err(format!("host.macos.workspace testId {id:?} requires a {description}, found {kind:?} {ty:?}"));
            }
        }
        Ok(())
    }
}
