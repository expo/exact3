//! The UIKit catalogue holds plan-site drawings followed, only when needed,
//! by named Forma templates. All shapes use the same vector record format.
use exact_plan::Plan;
use exact_plan_kernel_helpers::bridge::icon_of;
use exact_schema::{Icon, NodeType};
use std::collections::BTreeMap;

fn templates(plan: &Plan) -> impl Iterator<Item = (&str, Icon<'_>)> {
    plan.icons.iter().filter_map(|row| {
        let icon = icon_of(plan, row)?;
        Some((icon.apple_template()?, icon))
    })
}

pub fn needed(plan: &Plan) -> bool {
    plan.nodes
        .iter()
        .any(|n| n.node_type == NodeType::Svg as u8)
        || templates(plan).next().is_some()
}

pub fn bake(plan: &Plan) -> Result<Vec<u8>, String> {
    fn put(out: &mut Vec<u8>, value: &[u8]) -> Result<(), String> {
        let length = u32::try_from(value.len()).map_err(|_| "icon exceeds the catalogue limit")?;
        out.extend(length.to_le_bytes());
        out.extend(value);
        Ok(())
    }
    let mut bytes = exact_vector::bake(plan)?;
    let mut named = BTreeMap::new();
    for (name, icon) in templates(plan) {
        if let Some(previous) = named.insert(name, icon) {
            if previous != icon {
                return Err(format!(
                    "two template shapes use {name:?}, give the assets distinct paths"
                ));
            }
        }
    }
    if !named.is_empty() {
        bytes.extend(
            u32::try_from(named.len())
                .map_err(|_| "too many template icons")?
                .to_le_bytes(),
        );
        for (name, icon) in named {
            let record = exact_vector::lower::template(icon.view_box, icon.path, icon.even_odd)
                .and_then(|r| exact_vector::record::try_encode(&r))
                .map_err(|why| format!("icon {name:?}: {why}"))?;
            put(&mut bytes, name.as_bytes())?;
            put(&mut bytes, &record)?;
        }
    }
    Ok(bytes)
}
