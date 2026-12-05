//! Pure host-edge URL canonicalization, viewport validation, and observation reading
//! shared by `engine/core-engine` and web/native hosts (LLP 1172.023.000, LLP 1210.000 D1).
#![forbid(unsafe_code)]

mod web_entry;
pub use web_entry::web_entry_url;

use exact_engine_api::{Observation, Refusal, Verdict, Viewport};

/// Validate that viewport dimensions and body font size are positive finite points.
pub fn valid(v: Viewport) -> bool {
    [v.width, v.height, v.font]
        .into_iter()
        .all(|n| n.is_finite() && n > 0.)
}

/// Selected with the router link so a core host links no URL codec.
pub type Url = fn(&exact_plan::Plan, Option<&str>) -> Result<String, Refusal>;

/// `None` validates the plan's route table at construction; `Some` canonicalizes a URL.
pub fn canonical_url(plan: &exact_plan::Plan, raw: Option<&str>) -> Result<String, Refusal> {
    use exact_location::{canonical, undeclared, Declared};
    let mut ty = plan.slot(plan.router.ok_or_else(undeclared)?).ty;
    for name in ["tabs", "stack", "params"] {
        let fields = plan.type_(ty).fields;
        let field = fields
            .iter()
            .map(|id| plan.field(id))
            .find(|f| plan.str(f.name) == name);
        ty = field.ok_or_else(undeclared)?.ty;
        if name != "params" {
            ty = plan.type_(ty).elem.ok_or_else(undeclared)?;
        }
    }
    let declared = plan.type_(ty).fields;
    let params: Vec<_> = declared
        .iter()
        .map(|f| plan.str(plan.field(f).name))
        .collect();
    let queries: Vec<_> = plan.query_params.iter().map(|q| plan.str(q.name)).collect();
    let rows: Vec<_> = plan
        .routes
        .iter()
        .map(|r| Declared {
            name: plan.str(r.name),
            pattern: plan.str(r.pattern),
            parent: r.parent.map(|p| p.0 as usize),
            notfound: r.notfound,
        })
        .collect();
    canonical(&rows, &params, &queries, raw)
}

/// Read the checked UTF-8 range of an observation.
#[doc(hidden)]
#[inline(always)]
pub fn observation_text(record: Observation, value: &[u8]) -> Result<&str, Verdict> {
    value
        .get(record.value_offset as usize..)
        .and_then(|v| v.get(..record.value_count as usize))
        .and_then(|v| std::str::from_utf8(v).ok())
        .ok_or(Verdict::Dropped)
}
