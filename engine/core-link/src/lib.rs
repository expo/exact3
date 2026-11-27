//! Emit the selected evaluator roots at build time.
#![forbid(unsafe_code)]
use exact_plan::Plan;
use std::{collections::BTreeSet, fmt::Write};

/// A Rust expression for the plan's runtime links. Matching the complete
/// wire body prevents a different plan's operand from selecting stale code.
pub fn emit(p: &Plan) -> Result<String, String> {
    let admission = exact_core_plan::admit(p)?;
    if !admission.missing.is_empty() {
        return Err(format!(
            "implement missing format-6 constructs: {:?}",
            admission.missing
        ));
    }
    let mut out = String::from("exact_core_plan::Links {\n    body: |wire| match wire {\n");
    if exact_core_plan::needs_session(p, &admission.used) {
        let mut bodies = BTreeSet::new();
        p.each_code(&mut |row| {
            if row.len > 0 {
                bodies.insert(p.code(row));
            }
        });
        for bytes in bodies {
            let code = exact_core_eval::linked_body(bytes)?;
            writeln!(
                out,
                "        {bytes:?} => Ok(({}).to_vec()),",
                code.trim_end()
            )
            .unwrap();
        }
    }
    out.push_str("        _ => Err(\"unlinked Contract body; regenerate the evaluator links\".into()),\n    },\n");
    let routes = if p.router.is_some() {
        "Some(exact_core_eval::routes::Routes::from_launch)"
    } else {
        "None"
    };
    let regions = if p.regions.is_empty() {
        "None"
    } else {
        "Some(exact_core_plan::REGIONS)"
    };
    writeln!(out, "    routes: {routes},\n    regions: {regions},\n}}").unwrap();
    Ok(out)
}
