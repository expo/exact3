//! Check app.ts against this publication's Contract source signatures (LLP 1172.011).
use super::{app_source, esm::Inputs};
use exact_diag::{Class, Diagnostic, Id, Range, Severity};
use exact_js_ts_build::{check_collected, Tools};

pub(crate) const SKIPPED: Id = Id {
    name: "web.ts-check-skipped",
    title: "TypeScript signature checks were skipped",
    class: Class::Finding,
    severity: Severity::Warning,
};

pub(crate) fn check(
    plan: &exact_plan::Plan,
    map: &contract::SourceMap,
    inputs: &Inputs,
) -> Result<Option<Diagnostic>, Box<Diagnostic>> {
    let tools = match Tools::resolve() {
        Ok(tools) => tools,
        Err(error) => {
            return Ok(Some(Diagnostic::new(SKIPPED, format!(
                "TypeScript checking of app.ts and its Contract source signatures was skipped. {error}"
            ))))
        }
    };
    let declarations = map
        .publication_declarations(plan, true, false)
        .and_then(|d| d.ok_or_else(|| "Missing app.ts source declarations".to_string()))
        .map_err(|message| {
            crate::diagnostic::refusal(
                crate::diagnostic::INPUT,
                message,
                "Check the Contract sources",
            )
        })?;
    let plan = declarations.widget_sources.as_ref().unwrap_or(plan);
    let names = plan
        .sources
        .iter()
        .map(|s| plan.str(s.name))
        .filter(|name| app_source(plan, name))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    check_collected(&tools, inputs, &declarations.text, &names).map_err(|error| {
        let mut diagnostic = Diagnostic::new(
            Id {
                name: error.code,
                title: "The app.ts module failed TypeScript checking",
                class: Class::Finding,
                severity: Severity::Error,
            },
            error.message,
        );
        if let Some(at) = error.location {
            let name = at.file.to_string_lossy().replace('\\', "/");
            if let Some(text) = inputs
                .get(&name)
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
            {
                let start = text
                    .split_inclusive('\n')
                    .take(at.line.saturating_sub(1) as usize)
                    .map(str::len)
                    .sum::<usize>()
                    + at.col.saturating_sub(1) as usize;
                diagnostic.range = Some(Range::in_text(name, text, start, start));
            }
        }
        Box::new(diagnostic)
    })?;
    Ok(None)
}
