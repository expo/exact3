//! Zero-subprocess in-process iOS stampability classifier (`exact build ios --plan`,
//! `LLP 1242` D4, `LLP 1172.010` Q1).

use crate::fs_confined::sorted_entries;
use crate::host_manifest::{sha256_hex, HostPackManifest, HostPartPin, HostTemplate};
use crate::manifest_impact::{self, ManifestImpact};
use crate::plist::{
    derive_plan_grants, options_from_manifest, render_entitlements_plist, render_privacy_manifest,
    EntitlementsOptions,
};
use crate::{Flavor, SdkTarget, StampError};
use contract::PortCompiled;
use exact_module_schema::closure::{
    check_ota_containment, ArtifactKind, ArtifactSurfaceSet, SurfaceEntry,
};
use exact_plan::{BindingKind, NodesId, Plan};
use exact_toolchain_api::{plan_ios_build_mode, HostBuildMode, HostEnvironment, Target};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeReason {
    pub kind: String,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

fn push(
    out: &mut Vec<NativeReason>,
    kind: &str,
    detail: impl Into<String>,
    path: Option<&str>,
    key: Option<String>,
) {
    out.push(NativeReason {
        kind: kind.into(),
        detail: detail.into(),
        path: path.map(str::to_string),
        key,
    });
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassifiedHost {
    pub part: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part_bytes: Option<u64>,
    pub host_id: String,
    pub engine: String,
    pub style_column: String,
    pub host_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub core_admission_digest: Option<String>,
    pub commit: String,
    pub target: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanClassification {
    pub flavor: Flavor,
    pub sdk: SdkTarget,
    pub stampable: bool,
    pub build_mode: Option<HostBuildMode>,
    pub plan_digest: String,
    pub host: ClassifiedHost,
    pub native_reasons: Vec<NativeReason>,
    pub grants: Vec<String>,
    pub entitlements: String,
    pub privacy_manifest: String,
    pub symbol_archive: Option<String>,
}

pub struct ClassifyRequest<'a> {
    pub app_dir: &'a Path,
    pub flavor: Flavor,
    pub sdk: SdkTarget,
    pub host_target: Target,
    pub host_env: HostEnvironment,
    pub host_manifest: &'a HostPackManifest,
    pub part_pin: Option<&'a HostPartPin>,
}

pub(crate) struct ClassifiedCompiled {
    pub classification: PlanClassification,
    pub manifest: contract::Manifest,
    pub plan: Plan,
    pub plan_bytes: Vec<u8>,
    pub map: contract::SourceMap,
}

pub fn classify(req: &ClassifyRequest<'_>) -> Result<PlanClassification, StampError> {
    Ok(classify_and_compile(req)?.classification)
}

pub(crate) fn classify_and_compile(
    req: &ClassifyRequest<'_>,
) -> Result<ClassifiedCompiled, StampError> {
    let contract_path = req.app_dir.join("app.contract");
    if !contract_path.is_file() {
        return Err(StampError::new(
            "stamp.no-contract",
            format!("no app.contract found at `{}`", contract_path.display()),
        ));
    }
    let manifest = contract::Manifest::read(req.app_dir)
        .map_err(|e| StampError::new("stamp.manifest-invalid", format!("invalid app.json: {e}")))?;
    let template = req.host_manifest.select_template(req.sdk)?;
    let mut reasons = Vec::new();
    if req.flavor == Flavor::Release {
        push(
            &mut reasons,
            "release_requires_catalogue_link",
            "release builds always use per-app dead-stripped catalogue linking (LLP 1242 §1)",
            None,
            None,
        );
    }
    classify_manifest(&manifest, template, &mut reasons);
    if req.app_dir.join("delivery.json").is_file() {
        push(
            &mut reasons,
            "ota_store_requires_native_binary",
            "delivery.json selects the signed update runtime, which needs a per-app iOS link",
            Some("delivery.json"),
            None,
        );
    }
    scan_dir(req.app_dir, req.app_dir, template, &mut reasons)?;

    let compiled =
        contract::compile_path_ported_for_target(&contract_path, "ios").map_err(|errors| {
            let messages = errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            StampError::new(
                "stamp.compile-failed",
                format!("Contract compile failed: {messages}"),
            )
        })?;
    let (plan, map, is_collection) = match compiled {
        PortCompiled::Ordinary(p, m) => (p, m, false),
        PortCompiled::Collection(c) => {
            push(
                &mut reasons,
                "origin_collection_unsupported",
                format!(
                    "prebuilt hosts do not yet carry origin collection `{}`",
                    c.plan.declaration().name
                ),
                Some("app.contract"),
                None,
            );
            (c.plan.plan().clone(), c.map, true)
        }
    };
    if let Err(errors) = contract::check_plan_target(&plan, "ios", Some(&map), &contract_path) {
        for err in errors {
            push(
                &mut reasons,
                "target_unsupported",
                err.to_string(),
                Some("app.contract"),
                None,
            );
        }
    }
    let plan_bytes = plan.encode();
    let plan_digest = sha256_hex(&plan_bytes);
    if !is_collection {
        classify_plan(&plan, req.app_dir, template, &mut reasons)?;
    }

    let grants: Vec<String> = derive_plan_grants(&plan).into_iter().collect();
    let grant_refs: Vec<&str> = grants.iter().map(String::as_str).collect();
    let privacy_manifest = render_privacy_manifest(&grant_refs, &template.required_privacy_apis);
    let entitlements = match options_from_manifest(
        &manifest,
        None,
        None,
        None,
        &template.executable_name,
        None,
        Vec::new(),
    ) {
        Ok((_, ent)) => render_entitlements_plist(&ent),
        Err(e) => {
            push(
                &mut reasons,
                "invalid_ios_manifest_value",
                e.message,
                Some("app.json"),
                None,
            );
            render_entitlements_plist(&EntitlementsOptions::default())
        }
    };

    let stampable = req.flavor == Flavor::Development && reasons.is_empty();
    let build_mode = plan_ios_build_mode(
        req.host_target,
        req.flavor == Flavor::Release,
        stampable,
        req.host_env,
    )
    .ok();
    let symbol_archive = template
        .symbols_id
        .clone()
        .or_else(|| (req.flavor == Flavor::Release).then(|| "exact-symbols-ios.tar.zst".into()));

    let host = ClassifiedHost {
        part: req.sdk.part_name().into(),
        part_sha256: req.part_pin.map(|p| p.sha256.clone()),
        part_bytes: req.part_pin.map(|p| p.archive_bytes),
        host_id: template.id.clone(),
        engine: template.engine.clone(),
        style_column: template.style_column.clone(),
        host_digest: template.executable_sha256.clone(),
        core_admission_digest: template.core_admission_digest.clone(),
        commit: req.host_manifest.commit.clone(),
        target: req.host_manifest.target.clone(),
    };
    Ok(ClassifiedCompiled {
        classification: PlanClassification {
            flavor: req.flavor,
            sdk: req.sdk,
            stampable,
            build_mode,
            plan_digest,
            host,
            native_reasons: reasons,
            grants,
            entitlements,
            privacy_manifest,
            symbol_archive,
        },
        manifest,
        plan,
        plan_bytes,
        map,
    })
}

fn classify_manifest(
    manifest: &contract::Manifest,
    template: &HostTemplate,
    reasons: &mut Vec<NativeReason>,
) {
    let Some(root) = manifest.json.as_object() else {
        return;
    };
    for (key, value) in root.iter().collect::<BTreeMap<_, _>>() {
        match manifest_impact::top_level(key) {
            None => push(
                reasons,
                "unknown_manifest_key",
                format!("unclassified key `{key}` fails closed"),
                Some("app.json"),
                Some(format!("/{key}")),
            ),
            Some(
                ManifestImpact::MetadataOnly
                | ManifestImpact::StampPlist
                | ManifestImpact::StampEntitlements,
            ) => {}
            Some(ManifestImpact::Scoped) if key == "app" => {
                if let Some(obj) = value.as_object() {
                    for k in obj.keys().collect::<BTreeSet<_>>() {
                        if manifest_impact::app_key(k).is_none() {
                            push(
                                reasons,
                                "unknown_manifest_key",
                                format!("unclassified key `app.{k}` fails closed"),
                                Some("app.json"),
                                Some(format!("/app/{k}")),
                            );
                        }
                    }
                }
            }
            Some(ManifestImpact::Scoped) if key == "host" => classify_host(value, reasons),
            Some(ManifestImpact::Scoped) => {}
            Some(ManifestImpact::StampPayload) => match key.as_str() {
                "deploy" => {
                    if let Some(mode) = value.pointer("/store/ios").and_then(|v| v.as_str()) {
                        if mode != "0" {
                            push(
                                reasons,
                                "ota_store_requires_native_binary",
                                format!(
                                    "deploy.store.ios = {mode:?} links the OTA store (LLP 1172.014 E1)"
                                ),
                                Some("app.json"),
                                Some("/deploy/store/ios".into()),
                            );
                        }
                    }
                }
                "typescript" | "env" if !template.has_ibex_runtime() => {
                    push(
                        reasons,
                        "ibex_runtime_unlinked",
                        format!("`{key}` requires runtime/ibex3 in host surface_set (LLP 1208)"),
                        Some("app.json"),
                        Some(format!("/{key}")),
                    );
                }
                _ => {}
            },
            Some(ManifestImpact::NativeBinary) => {
                classify_native_key(manifest, key, value, reasons)
            }
        }
    }
}

fn classify_host(value: &serde_json::Value, reasons: &mut Vec<NativeReason>) {
    let Some(host_obj) = value.as_object() else {
        return;
    };
    for (plat, plat_val) in host_obj.iter().collect::<BTreeMap<_, _>>() {
        match manifest_impact::host_platform(plat) {
            None => push(
                reasons,
                "unknown_manifest_key",
                format!("unclassified key `host.{plat}` fails closed"),
                Some("app.json"),
                Some(format!("/host/{plat}")),
            ),
            Some(ManifestImpact::Scoped) if plat == "ios" => {
                if let Some(ios) = plat_val.as_object() {
                    for (k, v) in ios.iter().collect::<BTreeMap<_, _>>() {
                        match manifest_impact::host_ios_key(k) {
                            None => push(
                                reasons,
                                "unknown_manifest_key",
                                format!("unclassified key `host.ios.{k}` fails closed"),
                                Some("app.json"),
                                Some(format!("/host/ios/{k}")),
                            ),
                            Some(ManifestImpact::NativeBinary)
                                if k == "infoPlist" || k == "entitlements" =>
                            {
                                push(
                                    reasons,
                                    "raw_plist_or_entitlements_refused",
                                    format!("raw `host.ios.{k}` dictionaries are refused"),
                                    Some("app.json"),
                                    Some(format!("/host/ios/{k}")),
                                );
                            }
                            Some(ManifestImpact::NativeBinary)
                                if (k == "backgroundModes"
                                    && v.as_array().is_some_and(Vec::is_empty))
                                    || (k == "webBrowser" && v.as_bool() == Some(false)) => {}
                            Some(ManifestImpact::NativeBinary) => {
                                push(
                                    reasons,
                                    "manifest_native_binary",
                                    format!("`host.ios.{k}` requires a native iOS binary"),
                                    Some("app.json"),
                                    Some(format!("/host/ios/{k}")),
                                );
                            }
                            Some(_) => {}
                        }
                    }
                }
            }
            Some(_) => {}
        }
    }
}

fn classify_native_key(
    manifest: &contract::Manifest,
    key: &str,
    value: &serde_json::Value,
    reasons: &mut Vec<NativeReason>,
) {
    match key {
        "rust" if manifest.rust_mode("ios", true).ok() == Some("off") => {}
        "link" => {
            if let Some(arr) = value.as_array() {
                if arr.is_empty() {
                    return;
                }
                if arr.iter().any(|v| v.as_str() == Some("sqlite")) {
                    push(
                        reasons,
                        "sqlite_unlinked",
                        "`link` requests `sqlite`, excluded from prebuilt hosts (rules/DEFERRED.md)",
                        Some("app.json"),
                        Some("/link".into()),
                    );
                    return;
                }
            }
            push(
                reasons,
                "manifest_native_binary",
                format!("`link` requests native capabilities: {value}"),
                Some("app.json"),
                Some("/link".into()),
            );
        }
        "worlds" if value.as_object().is_some_and(|m| m.is_empty()) => {}
        "modules" | "launch" | "widgets" | "live_activities" | "shortcuts" | "file_handlers"
        | "protocol_handlers" | "data"
            if value.as_array().is_some_and(Vec::is_empty) => {}
        _ => push(
            reasons,
            "manifest_native_binary",
            format!("`{key}` requires a native iOS binary"),
            Some("app.json"),
            Some(format!("/{key}")),
        ),
    }
}

fn scan_dir(
    root: &Path,
    dir: &Path,
    template: &HostTemplate,
    reasons: &mut Vec<NativeReason>,
) -> Result<(), StampError> {
    for entry in sorted_entries(dir)? {
        let name = entry.file_name();
        let Some(s) = name.to_str() else { continue };
        if s.starts_with('.') || matches!(s, "target" | "node_modules") {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)
            .map_err(|e| StampError::new("stamp.io", format!("stat `{}`: {e}", path.display())))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if meta.is_dir() {
            if dir == root && matches!(s, "modules" | "worlds") {
                push(
                    reasons,
                    "native_module_dir",
                    format!("native directory `{rel}/`"),
                    Some(&rel),
                    None,
                );
            } else {
                scan_dir(root, &path, template, reasons)?;
            }
        } else if meta.is_file() {
            if dir == root && s == "app.ts" && !template.has_ibex_runtime() {
                push(
                    reasons,
                    "ibex_runtime_unlinked",
                    "app.ts requires runtime/ibex3 in host surface_set",
                    Some("app.ts"),
                    None,
                );
            }
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e, "swift" | "m" | "mm" | "c" | "cpp"))
            {
                push(
                    reasons,
                    "native_source_file",
                    format!("native source file `{rel}`"),
                    Some(&rel),
                    None,
                );
            }
        }
    }
    Ok(())
}

fn classify_plan(
    plan: &Plan,
    app_dir: &Path,
    template: &HostTemplate,
    reasons: &mut Vec<NativeReason>,
) -> Result<(), StampError> {
    if crate::gesture::needs_gesture_bridge(plan) {
        push(
            reasons,
            "gesture_bridge_unsupported",
            format!(
                "host `{}` lacks the native bridge for gestures and drag to reorder",
                template.id
            ),
            Some("app.contract"),
            None,
        );
    }
    let app_sources: Vec<&str> = plan
        .sources
        .iter()
        .map(|s| plan.str(s.name))
        .filter(|n| {
            plan.fetch_named(n).is_none()
                && plan.module_named(n).is_none()
                && !exact_plan::runner_owned_source(n)
        })
        .collect();
    if !app_sources.is_empty() {
        let path = app_dir
            .join("data/Cargo.toml")
            .is_file()
            .then_some("data/Cargo.toml");
        push(
            reasons,
            "app_data_source",
            format!("plan queries custom data sources {app_sources:?}"),
            path,
            None,
        );
    }
    if plan
        .nodes
        .iter()
        .any(|n| n.node_type == exact_schema::NodeType::Canvas as u8)
    {
        push(
            reasons,
            "canvas_surface",
            "plan uses Canvas nodes requiring an app-linked drawer or world crate",
            Some("app.contract"),
            None,
        );
    }
    if plan
        .nodes
        .iter()
        .any(|n| n.node_type == exact_schema::NodeType::Svg as u8)
    {
        if template.engine == "core" && !template.supports_surface("exact/vectors", "svg") {
            push(
                reasons,
                "svg_vectors_unsupported",
                format!("host `{}` does not yet link SVG vectors", template.id),
                Some("app.contract"),
                None,
            );
        } else if let Err(err) = exact_vector::bake(plan) {
            push(
                reasons,
                "svg_bake_refused",
                format!("SVG bake refused: {err}"),
                Some("app.contract"),
                None,
            );
        }
    }
    if plan
        .nodes
        .iter()
        .any(|n| n.node_type == exact_schema::NodeType::Image as u8)
        && template.engine == "core"
        && !template.supports_surface("exact/images", "image")
    {
        push(
            reasons,
            "images_unsupported",
            format!("host `{}` does not yet link image loading", template.id),
            Some("app.contract"),
            None,
        );
    }
    if exact_core_link::plan_uses_video(plan)
        && template.engine == "core"
        && !template.supports_surface("exact/video", "video")
    {
        push(
            reasons,
            "video_unsupported",
            format!(
                "host `{}` does not yet link native video playback",
                template.id
            ),
            Some("app.contract"),
            None,
        );
    }
    if exact_core_link::plan_uses_native_views(plan)
        && template.engine == "core"
        && !template.supports_surface("exact/native-views", "native-views")
    {
        push(
            reasons,
            "native_views_unsupported",
            format!(
                "host `{}` cannot stamp app-owned Swift native views; build from source with `modules/apple/*.swift`",
                template.id
            ),
            Some("modules/apple"),
            None,
        );
    }
    if exact_core_link::plan_uses_material(plan)
        && template.engine == "core"
        && !template.supports_surface("exact/material", "material")
    {
        push(
            reasons,
            "material_unsupported",
            format!(
                "host `{}` does not yet link native glass/material views",
                template.id
            ),
            Some("app.contract"),
            None,
        );
    }
    if exact_core_link::plan_uses_native_tab_bar(plan)
        && template.engine == "core"
        && !template.supports_surface("exact/tab-bar", "tab-bar")
    {
        push(
            reasons,
            "tab_bar_unsupported",
            format!(
                "host `{}` does not yet link native UITabBarController projection",
                template.id
            ),
            Some("app.contract"),
            None,
        );
    }
    if (exact_core_link::plan_uses_custom_fonts(plan)
        || !crate::plist::collect_bundled_fonts(app_dir, plan).is_empty())
        && template.engine == "core"
        && !template.supports_surface("exact/fonts", "fonts")
    {
        push(
            reasons,
            "custom_fonts_unsupported",
            format!(
                "host `{}` does not yet link custom font stack registration",
                template.id
            ),
            Some("app.contract"),
            None,
        );
    }
    for h in &plan.hatches {
        push(
            reasons,
            "native_hatch",
            format!("plan declares native hatch `{}`", plan.str(h.word)),
            Some("app.contract"),
            None,
        );
    }
    check_surfaces(plan, template, reasons);
    for (node, style) in uikit_style_refusals(plan) {
        push(
            reasons,
            "uikit_style_unsupported",
            format!("UIKit cannot present style `{style}` on plan node {node}"),
            Some("app.contract"),
            None,
        );
    }
    if template.engine == "core" {
        let column = template.parse_style_column()?;
        let core_res = exact_core_link::dynamic(column).admit(plan).and_then(|a| {
            exact_core_plan::require_supported::<
                { exact_core_link::dynamic(exact_core_plan::StyleColumn::Web).selection() },
            >(&a)
        });
        if let Err(err) = core_res {
            push(
                reasons,
                "core_engine_unsupported",
                err,
                Some("app.contract"),
                None,
            );
        }
    }
    Ok(())
}

fn check_surfaces(plan: &Plan, template: &HostTemplate, reasons: &mut Vec<NativeReason>) {
    let mut entries = BTreeSet::new();
    let mut add = |pkg: &str, kind: &str, sym: &str, digest: &str| {
        if !pkg.is_empty() {
            entries.insert(SurfaceEntry {
                package_id: pkg.into(),
                provider: "ios".into(),
                slice: "default".into(),
                symbol_kind: kind.into(),
                symbol_name: sym.into(),
                target_schema_digest: digest.into(),
            });
        }
    };
    for m in &plan.modules {
        add(
            plan.str(m.package),
            "operation",
            plan.str(m.extension),
            plan.str(m.declared),
        );
    }
    for e in &plan.module_events {
        add(
            plan.str(e.package),
            "event",
            plan.str(e.extension),
            plan.str(e.declared),
        );
    }
    for v in &plan.views {
        add(plan.str(v.package), "view", plan.str(v.tag), "");
    }
    if entries.is_empty() {
        return;
    }
    let cand = ArtifactSurfaceSet {
        artifact_kind: ArtifactKind::MainExecutable,
        artifact_id: template.surface_set.artifact_id.clone(),
        entries,
        surface_digest: String::new(),
    };
    if let Err(violations) =
        check_ota_containment(std::slice::from_ref(&template.surface_set), &[cand])
    {
        for v in violations {
            push(
                reasons,
                "surface_not_linked",
                v.reason,
                Some("app.contract"),
                None,
            );
        }
    }
}

/// Walk every ancestor `NodesId` reachable from `(start, start_arm)`, traversing regions,
/// compiled-once `component_defs`/`component_uses`, and `component_slots` call-site boundaries
/// (`LLP 1243.002` D1/D4).
pub fn ancestor_nodes(
    plan: &Plan,
    start: Option<NodesId>,
    start_arm: Option<exact_plan::ArmsId>,
) -> Vec<NodesId> {
    let mut visited_nodes = BTreeSet::new();
    let mut visited_arms = BTreeSet::new();
    let mut out = Vec::new();
    let mut stack = vec![(start, start_arm)];
    while let Some((node, arm)) = stack.pop() {
        if let Some(id) = node {
            if visited_nodes.insert(id.0) {
                out.push(id);
                let row = plan.node(id);
                stack.push((row.parent, row.arm));
            }
            continue;
        }
        let Some(arm_id) = arm else { continue };
        if !visited_arms.insert(arm_id.0) {
            continue;
        }
        let region_id = plan.arm(arm_id).region;
        let region = plan.region(region_id);
        if region.parent.is_some() || region.arm.is_some() {
            stack.push((region.parent, region.arm));
            continue;
        }
        for (def_idx, def) in plan.component_defs.iter().enumerate() {
            if plan.arm(def.arm).region == region_id {
                for u in &plan.component_uses {
                    if u.def.0 == def_idx as u32 {
                        stack.push((u.parent, u.arm));
                    }
                }
            }
        }
        for uf in &plan.component_use_frames {
            if uf
                .slot_arm
                .is_some_and(|slot_arm| plan.arm(slot_arm).region == region_id)
            {
                let u = plan.component_use(uf.use_id);
                for sl in &plan.component_slots {
                    if sl.def == u.def {
                        stack.push((sl.parent, sl.arm));
                    }
                }
                stack.push((u.parent, u.arm));
            }
        }
    }
    out
}

/// All plan node indices that are SVG roots lowered by `exact_vector` or descendants of one,
/// crossing conditional arms, `component_uses`, and `component_slots`.
pub fn vector_sites(plan: &Plan) -> BTreeSet<u32> {
    let (records, _) = exact_vector::lower::lower_plan(plan, None);
    let mut sites: BTreeSet<_> = records.into_iter().map(|r| r.site).collect();
    if sites.is_empty() {
        return sites;
    }
    // Propagate in plan order. An arm can only enter a marked subtree
    // through a region, a component use or a slot rooted in that subtree.
    let mut ordered = true;
    for (i, node) in plan.nodes.iter().enumerate() {
        if let Some(parent) = node.parent {
            if parent.0 as usize >= i {
                ordered = false;
                break;
            }
            if sites.contains(&parent.0) {
                sites.insert(i as u32);
            }
        }
    }
    let mut boundaries = plan
        .regions
        .iter()
        .filter_map(|r| r.parent)
        .chain(plan.component_uses.iter().filter_map(|u| u.parent))
        .chain(plan.component_slots.iter().filter_map(|s| s.parent));
    if ordered && !boundaries.any(|p| sites.contains(&p.0)) {
        return sites;
    }
    (0..plan.nodes.len() as u32)
        .filter(|id| {
            ancestor_nodes(plan, Some(NodesId(*id)), None)
                .into_iter()
                .any(|nid| sites.contains(&nid.0))
        })
        .collect()
}

fn has_heading(plan: &Plan, node: &exact_plan::NodesRow) -> bool {
    node.bindings.iter().map(|id| plan.binding(id)).any(|b| {
        b.kind == BindingKind::Prop && u32::from(b.id) == exact_scene::UIKIT_HEADING_PROPERTY
    })
}

pub fn uikit_style_refusals(plan: &Plan) -> Vec<(u32, &'static str)> {
    let vectors = vector_sites(plan);
    plan.nodes
        .iter()
        .enumerate()
        .filter(|(i, _)| !vectors.contains(&(*i as u32)))
        .flat_map(|(i, n)| {
            n.bindings
                .iter()
                .map(|id| plan.binding(id))
                .filter(|b| b.kind == BindingKind::Style)
                .filter_map(move |b| {
                    let (name, carried, heading_only, _) =
                        exact_scene_images::uikit_style(b.id.into()).expect("plan style row");
                    let carried =
                        carried || exact_scene::uikit_style(b.id.into()).is_some_and(|r| r.1);
                    (!carried && !(heading_only && has_heading(plan, &n)))
                        .then_some((i as u32, name))
                })
        })
        .collect()
}
