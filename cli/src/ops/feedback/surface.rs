//! Compiler-emitted, identifier-free Tier 2 structural summary for `exact3`
//! (`exact3-structural-v1`). Emits ONLY closed-vocabulary counts and host target enums —
//! ZERO component/state/action/field names and ZERO Contract source code.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Exact3SurfaceSummary {
    pub kind: String,
    pub screen_count: usize,
    pub state_count: usize,
    pub action_count: usize,
    pub host_targets: Vec<String>,
    pub audit_codes: Vec<String>,
}

pub fn compute_exact3_surface_summary(project_dir: &Path) -> Result<Exact3SurfaceSummary, String> {
    let contract_path = project_dir.join("app.contract");
    if !contract_path.is_file() {
        return Err("no app.contract found for --surface".into());
    }
    let src = fs::read_to_string(&contract_path).map_err(|e| format!("read app.contract: {e}"))?;
    let mut screen_count = 0usize;
    let mut state_count = 0usize;
    let mut action_count = 0usize;
    let mut audit_codes: BTreeSet<String> = BTreeSet::new();

    match contract_syntax::parse(&src) {
        Ok(file) => {
            screen_count = file.components.len();
            for comp in &file.components {
                state_count += comp.states.len();
                action_count += comp.actions.len() + comp.mutations.len() + comp.tasks.len();
            }
        }
        Err(_) => {
            audit_codes.insert("CONTRACT-SYNTAX".to_owned());
        }
    }

    let mut host_targets: BTreeSet<String> = BTreeSet::new();
    let app_json_path = project_dir.join("app.json");
    if let Ok(raw) = fs::read_to_string(&app_json_path) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(arr) = val.get("hosts").and_then(|v| v.as_array()) {
                for h in arr {
                    if let Some(s) = h.as_str() {
                        if matches!(
                            s,
                            "web"
                                | "ios"
                                | "macos"
                                | "android"
                                | "linux"
                                | "windows"
                                | "watchos"
                                | "tvos"
                        ) {
                            host_targets.insert(s.to_owned());
                        }
                    }
                }
            }
        }
    }
    if host_targets.is_empty() {
        host_targets.insert("web".to_owned());
    }

    Ok(Exact3SurfaceSummary {
        kind: "exact3-structural-v1".to_owned(),
        screen_count,
        state_count,
        action_count,
        host_targets: host_targets.into_iter().collect(),
        audit_codes: audit_codes.into_iter().collect(),
    })
}
