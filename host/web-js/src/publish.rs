use crate::{emit::Output, modes, symbols};
use exact_plan::Plan;
use exact_plan_kernel_helpers::uses::{uses, Capability};
use serde_json::{json, Value};
use std::path::Path;

pub(crate) fn install(
    dir: &Path,
    plan: &Plan,
    output: &Output,
    typescript: &str,
    plan_bytes: Option<&[u8]>,
    publication: Option<(Option<String>, String)>,
    dev_reload: bool,
    dev_sources: Option<String>,
    bindings: Value,
) -> Result<(), String> {
    let capabilities = uses(plan);
    let files = [Capability::Picker, Capability::Documents, Capability::Share]
        .into_iter()
        .any(|capability| capabilities.has(capability));
    let sounds = exact_plan_kernel_helpers::uses::runs_sounds(plan).then(|| {
        let table: Vec<_> = plan
            .sounds
            .iter()
            .map(|r| json!([plan.str(r.src), r.frames, r.rate]))
            .collect();
        json!(table).to_string()
    });
    let extensions = plan.package_extensions();
    let modules = (!extensions.is_empty()).then(|| {
        let sources: Vec<_> = plan
            .modules
            .iter()
            .map(|m| plan.str(plan.sources[m.source.0 as usize].name))
            .collect();
        json!({ "extensions": extensions, "sources": sources, "bindings": bindings }).to_string()
    });
    let canvas = (!output.canvas2d.is_empty()).then(|| {
        output
            .canvas2d
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    });
    let design = dev_reload.then(|| {
        let _every = modes::every(true);
        modes::design(plan).to_string()
    });
    let required = [
        ("app.js", output.js.as_str()),
        ("paint.js", &output.paint),
        ("app.css", &output.css),
        ("names.js", &output.names),
        ("pages.json", &output.pages),
        ("app.contract.d.ts", typescript),
    ];
    let flags = [
        ("files.flag", files),
        (
            "wakelock.flag",
            exact_plan_kernel_helpers::wakelock_bound(plan),
        ),
        (
            "orientationlock.flag",
            exact_plan_kernel_helpers::bound_prop(plan, exact_kernel::PropId::Orientationlock),
        ),
        ("markdown.flag", output.markdown),
        ("motion.flag", output.motion),
        ("editor.flag", output.editor),
        ("dialogs.flag", output.dialogs),
        ("flow.flag", output.flow),
    ];
    let due_input = (!plan.handlers.is_empty()).to_string();
    let roles = symbols::every();
    let optional = [
        ("sounds.flag", sounds.as_deref()),
        ("modules.flag", modules.as_deref()),
        ("canvas2d.flag", canvas.as_deref()),
        (
            "preloads.html",
            (!output.preloads.is_empty()).then_some(output.preloads.as_str()),
        ),
        ("viewport.txt", output.viewport.as_deref()),
        ("dev-design.json", design.as_deref()),
        ("dev-sources.json", dev_sources.as_deref()),
    ];
    let bind = plan.without_compiled_values().encode();
    let mut artifacts: Vec<_> = required
        .into_iter()
        .chain([
            ("due-input.flag", due_input.as_str()),
            ("symbol-roles.js", roles.as_str()),
        ])
        .map(|(name, text)| (dir.join(name), Some(text.as_bytes())))
        .chain(
            flags
                .into_iter()
                .map(|(name, used)| (dir.join(name), used.then_some(&b""[..]))),
        )
        .chain(
            optional
                .into_iter()
                .map(|(name, text)| (dir.join(name), text.map(str::as_bytes))),
        )
        .chain([(dir.join("app.bind.plan"), Some(bind.as_slice()))])
        .collect();
    let installed = dir.join("app.plan");
    if let Some((map, admission)) = &publication {
        artifacts.push((
            installed.with_extension("plan.map.json"),
            map.as_deref().map(str::as_bytes),
        ));
        artifacts.push((
            contract::package_admission_path(&installed),
            Some(admission.as_bytes()),
        ));
    }
    std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    contract::publish_plan_output(
        &installed,
        plan_bytes,
        artifacts
            .iter()
            .map(|(path, bytes)| (path.as_path(), *bytes)),
    )
    .map_err(|error| error.to_string())
}
