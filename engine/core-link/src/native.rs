use super::{emit_for_with_sites, Admission, AdmissionHost, StyleColumn, DYNAMIC_LITERAL_COLOURS};
use exact_plan::BindingsId;
use exact_plan::Plan;

/// Emit product-scoped links for a target native archive whose `exact_native` /
/// `exact_scene_admission` cfgs are known at build time (independent of the host tool's cfgs).
pub fn emit_native(
    p: &Plan,
    with_images: bool,
    tier2: bool,
    native: bool,
    scene_admission: bool,
) -> Result<String, String> {
    emit_native_with_colours(p, with_images, tier2, native, scene_admission, false)
}

/// Like [`emit_native`], optionally forcing literal-colour admission (`literal_colours = true`)
/// for target archives compiled with `--cfg exact_no_scene_colours` (`LLP 1252` D2.2).
pub fn emit_native_with_colours(
    p: &Plan,
    with_images: bool,
    tier2: bool,
    native: bool,
    scene_admission: bool,
    literal_colours: bool,
) -> Result<String, String> {
    let native_cfg = native.then_some(NativeTarget {
        scene_admission: Some(scene_admission),
        host: AdmissionHost::Portable,
    });
    emit_for(
        p,
        false,
        with_images,
        tier2,
        native_cfg,
        literal_colours,
        false,
    )
    .map(|(src, _)| src)
}

#[derive(Clone, Copy)]
pub(super) struct NativeTarget {
    pub scene_admission: Option<bool>,
    pub host: AdmissionHost,
}

/// Select UIKit presentation policies without changing admission for other native hosts.
pub fn emit_uikit(
    p: &Plan,
    with_images: bool,
    tier2: bool,
    native: bool,
    scene_admission: bool,
) -> Result<String, String> {
    emit_uikit_with_sites(
        p,
        with_images,
        tier2,
        native,
        scene_admission,
        false,
        &mut Vec::new(),
    )
}

/// Use the same admission and feature selection with development expression bodies.
pub fn emit_uikit_development(
    p: &Plan,
    with_images: bool,
    tier2: bool,
    native: bool,
    scene_admission: bool,
) -> Result<String, String> {
    emit_uikit_with_sites(
        p,
        with_images,
        tier2,
        native,
        scene_admission,
        true,
        &mut Vec::new(),
    )
}

/// Emit the selected archive links and identify paint bindings that lack a reader.
pub fn emit_uikit_with_sites(
    p: &Plan,
    with_images: bool,
    tier2: bool,
    native: bool,
    scene_admission: bool,
    development: bool,
    paint_gaps: &mut Vec<BindingsId>,
) -> Result<String, String> {
    let target = Some(NativeTarget {
        scene_admission: native.then_some(scene_admission),
        host: AdmissionHost::UIKit,
    });
    paint_gaps.clear();
    emit_for_with_sites(
        p,
        false,
        with_images,
        tier2,
        target,
        true,
        development,
        paint_gaps,
    )
    .map(|(src, _)| src)
}

/// Emit links with the command vocabulary and literal colours of the Mac archive.
pub fn emit_appkit(
    p: &Plan,
    with_images: bool,
    tier2: bool,
    native: bool,
    scene_admission: bool,
) -> Result<String, String> {
    appkit(p, with_images, tier2, native, scene_admission, false)
}

/// Use the same admission and feature selection with development expression bodies.
pub fn emit_appkit_development(
    p: &Plan,
    with_images: bool,
    tier2: bool,
    native: bool,
    scene_admission: bool,
) -> Result<String, String> {
    appkit(p, with_images, tier2, native, scene_admission, true)
}

fn appkit(
    p: &Plan,
    with_images: bool,
    tier2: bool,
    native: bool,
    scene_admission: bool,
    development: bool,
) -> Result<String, String> {
    let target = Some(NativeTarget {
        scene_admission: native.then_some(scene_admission),
        host: AdmissionHost::AppKit,
    });
    emit_for(p, false, with_images, tier2, target, true, development).map(|(src, _)| src)
}

/// Android supplies its native selection via the tool's own build configuration.
pub fn emit_module_development(p: &Plan, images: bool, tier2: bool) -> Result<String, String> {
    emit_for(
        p,
        false,
        images || exact_core_plan::IMAGE_NODES,
        tier2,
        None,
        false,
        true,
    )
    .map(|(src, _)| src)
}

pub(super) fn body_links(p: &Plan, session: bool, development: bool) -> Result<String, String> {
    use std::fmt::Write;
    let mut out = String::from("exact_core_plan::Links {\n");
    let mut bodies = std::collections::BTreeSet::new();
    if session {
        p.each_code(&mut |row| {
            if row.len > 0 {
                bodies.insert(p.code(row));
            }
        });
    }
    // Local packages can relocate every string operand without changing a host feature.
    // Validate the same code as a release, then resolve it from the current plan on boot.
    if session && development {
        for bytes in bodies {
            exact_core_eval::lower(bytes)?;
        }
        out.push_str(
            "    body: exact_core_eval::lower,\n    opcodes: exact_core_eval::supports,\n",
        );
    } else {
        out.push_str("    body: |wire| match wire {\n");
        for bytes in bodies {
            let code = exact_core_eval::linked_body(bytes)?;
            // The pattern checker recurses once per byte in a slice pattern.
            // Keep small dispatch tables intact and compare long bodies as slices.
            if bytes.len() > 256 {
                write!(out, "        _ if wire == b\"{}\"", bytes.escape_ascii()).unwrap();
            } else {
                write!(out, "        {bytes:?}").unwrap();
            }
            writeln!(out, " => Ok(({}).to_vec()),", code.trim_end()).unwrap();
        }
        out.push_str("        _ => Err(\"unlinked Contract body; regenerate the evaluator links\".into()),\n    },\n");
        // A product's bodies are its admission of instructions.
        out.push_str("    opcodes: |_| true,\n");
    }
    Ok(out)
}

pub(super) fn clipboard_admission_link(plan: &Plan) -> &'static str {
    if plan
        .modules
        .iter()
        .any(|row| exact_core_plan::clipboard_module(plan, row))
    {
        "Some(exact_core_plan::admit_clipboard::<true>)"
    } else if plan.strings.iter().any(|name| name == "copyText")
        && plan.module_named("copyText").is_none()
        && exact_core_plan::any_command(plan, |name, argc| name == "copyText" && argc == 1)
    {
        "Some(exact_core_plan::admit_clipboard::<false>)"
    } else {
        "None"
    }
}

/// Whether the compiled app needs the built-in clipboard writer and grants its use.
pub fn clipboard_writer(
    plan: &exact_plan::Plan,
    manifest: &serde_json::Value,
) -> Result<bool, String> {
    if !exact_core_plan::clipboard_writer_required(plan) {
        return Ok(false);
    }
    if exact_core_plan::any_command(plan, |name, argc| {
        argc != 1 && exact_core_plan::clipboard_command(plan, name)
    }) {
        return Err("copyText takes one text argument".into());
    }
    let granted = manifest
        .get("grants")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .any(|v| v.as_str() == Some("clipboard.write"));
    if !granted {
        return Err("copyText(text) requires the clipboard.write grant in app.json".into());
    }
    Ok(true)
}

/// Read the app's grant only when its plan uses the clipboard writer.
pub fn app_clipboard_writer(plan: &Plan, manifest: &std::path::Path) -> Result<bool, String> {
    if !exact_core_plan::clipboard_writer_required(plan) {
        return Ok(false);
    }
    let data = match std::fs::read(manifest) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", manifest.display()))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::Value::Null,
        Err(e) => return Err(format!("{}: {e}", manifest.display())),
    };
    clipboard_writer(plan, &data)
}

/// Inspect and require support under iOS literal-colour admission (`StyleColumn::Ios`,
/// `allow_roles = false`, `role_paint = false`) so macOS build hosts reject plans that an
/// iOS archive would refuse at runtime (`P13`).
pub fn admit_ios(plan: &Plan, with_images: bool) -> Result<Admission, String> {
    let mut links = DYNAMIC_LITERAL_COLOURS.in_column(StyleColumn::Ios);
    if with_images {
        links.property_mask |= exact_core_plan::IMAGES;
    }
    let admission = links
        .with_clipboard_writer(exact_core_plan::clipboard_writer_required(plan))
        .with_wakelock(exact_core_plan::wakelock_required(plan))
        .admit_on(AdmissionHost::UIKit, plan, |_, _| {})?;
    exact_core_plan::require_supported::<{ u32::MAX }>(&admission)?;
    Ok(admission)
}

pub(super) fn emit_for(
    p: &Plan,
    terminal: bool,
    images: bool,
    tier2: bool,
    target: Option<NativeTarget>,
    literal_colours: bool,
    development: bool,
) -> Result<(String, bool), String> {
    emit_for_with_sites(
        p,
        terminal,
        images,
        tier2,
        target,
        literal_colours,
        development,
        &mut Vec::new(),
    )
}

pub const UIKIT_PAINT_REPAIR: &str = "Choose supported literal values in every branch. For example, use accent-color=(selected ? \"#146428\" : \"#243855\").";

pub(super) fn paint_refusal(p: &Plan, gaps: &[BindingsId]) -> String {
    let fields: std::collections::BTreeSet<_> = gaps
        .iter()
        .filter_map(|&id| {
            exact_kernel_style::StyleId::from_bit(p.binding(id).id.into())
                .map(|style| style.name().replace('_', "-"))
        })
        .collect();
    format!(
        "The specialized iOS product has no paint reader for {}. {UIKIT_PAINT_REPAIR}",
        fields.into_iter().collect::<Vec<_>>().join(", ")
    )
}
