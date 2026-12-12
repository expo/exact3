use crate::{
    artifact, ledger, root, run, run_swift, sdk_tool, strings, tool_command, Failure, Result,
};
use exact_op::Outcome;
use prebuilt::ResidentKind;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub simulator: bool,
    pub development: bool,
    pub reference: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Product {
    pub bundle: PathBuf,
    pub executable: PathBuf,
    pub identifier: String,
    pub executable_bytes: u64,
    pub bundle_bytes: u64,
    pub ledger: BTreeMap<String, u64>,
}

pub fn prebuild(simulator: bool) -> Result<()> {
    prepare_catalogue(simulator).map(drop)
}

/// Opt-in pre-warm of the `ibex-carrier` staticlibs for full-stack apps (`LLP 1208`, `P9`).
/// Never run during default `prebuild` so pure Contract+Rust users pay zero Ibex build cost.
pub fn prebuild_ibex_carrier(simulator: bool) -> Result<()> {
    let target = catalogue::target(simulator);
    for (catalogue, piece) in [
        ("rust-native", "session"),
        ("rust-native", "shown"),
        ("rust-native", "images_shown"),
    ] {
        swift_hooks::optional_feature_session_archive(target, catalogue, piece, false, true)?;
    }
    Ok(())
}

pub(crate) fn prepare_catalogue(simulator: bool) -> Result<PathBuf> {
    catalogue::prepare(simulator)
}
/// The optimized host inputs `input-check` reads, where Cargo put them.
pub fn prebuild_host() -> Result<HostInputs> {
    catalogue::prepare_host()
}
#[cfg(test)]
pub(crate) fn core_product_tier2_plan_check(
    plan: &exact_plan::Plan,
) -> (bool, bool, bool, String, Vec<PathBuf>) {
    let mut own = core_product::Selected::of(&BuildAction::LinkOwn(core_product::Own::Core));
    let promotions = crate::selection::tier2_text_promotions(plan);
    if !promotions.is_empty() && !own.is_tier2() {
        let _ = own.promote_tier2();
    }
    let vectors = crate::selection::native(plan, "Svg");
    let images = crate::selection::native(plan, "Image");
    let typography = crate::selection::typography(plan);
    let native_hints = crate::selection::native_hints(plan);
    let scene_admission = crate::selection::native(plan, "Head")
        || crate::selection::landmarks(plan)
        || crate::selection::colour_scopes(plan);
    let (h, swift) = scene_headers::scene_headers(
        scene_admission,
        vectors,
        native_hints,
        typography,
        images,
        own.is_tier2(),
    );
    let expected_idx = if scene_admission {
        3
    } else if native_hints {
        2
    } else if typography {
        1
    } else {
        0
    };
    let uses_vectors_tier2_headers = own.is_tier2()
        && vectors
        && (h, swift) == exact_scene_images::TIER2_VECTORS_HEADERS[expected_idx];
    let mut links_swift = String::new();
    swift_hooks::SwiftHooks {
        tier2_text: own.is_tier2(),
        tier2_stress_lab: own.has_tier2_stress_lab(),
        ..Default::default()
    }
    .emit(&mut links_swift);
    let mut sources = Vec::new();
    own.mark(&mut sources);
    (
        own.is_tier2(),
        own.has_tier2_stress_lab(),
        uses_vectors_tier2_headers,
        links_swift,
        sources,
    )
}

#[cfg(test)]
pub(crate) use catalogue::device_cargo;
pub use catalogue::HostInputs;
pub fn prebuild_resident() -> Result<()> {
    prebuilt::prepare(|_| Ok(())).map(|_| ())
}
pub fn catalogue_archive(simulator: bool, directory: &str, piece: &str) -> Result<PathBuf> {
    Ok(catalogue::read(simulator)?
        .join(directory)
        .join(catalogue::target(simulator))
        .join("release")
        .join(format!("libexact_apple_{piece}.a")))
}
include!("build/archive_recipes.rs");
pub mod account_origin;
mod auth;
mod canvas;
mod delivery;
mod frame_health;
pub(crate) mod native_views;
mod sdui;
mod world;
mod world_target;
pub use canvas::typecheck_caltrain_canvas_inputs;
pub use world_target::{build_target_world_archive, build_target_world_archive_with_options};
mod captured_inputs;
pub use captured_inputs::{CapturedInputs, LinkSelection};
mod catalogue;
mod core_product;
pub use core_product::{
    build_app_core, build_app_core_from, build_app_core_seed, build_core, build_core_seed,
    build_dev_device, build_observed_pair, build_target_core_archive,
    build_target_dynamic_core_archive, build_tier2, core_archive_recipe, CoreArchivePlan,
};
pub mod dev_host;
mod images;
mod origin;
mod origin_product;
pub use origin_product::{
    build as build_origin_product, build_probe as build_origin_probe, build_target_origin_archive,
    build_target_origin_archive_with_options,
};
mod products;
use products::app_product;
pub use products::{
    build, build_app, build_app_from, build_image_field_probe, build_resident, build_resident_from,
    compile_app, product_directory,
};
mod paths;
use paths::{list_fixtures, source_paths};
pub mod prebuilt;
mod publication;
pub use publication::build_app_with_launch_audit;
mod scene_headers;
mod swift_hooks;
mod swift_link;
pub use paths::build_scroll_only_automation_seed;
pub use publication::outcome;
use publication::{directory_bytes, launch_link, worlds};
#[cfg(test)]
use publication::{plist, plist_for_world};
pub use scene_headers::scene_headers;
pub use swift_hooks::{
    emit_image_loader_hooks, emit_row_raster_list_links, scene_catalogue, TIER2_TEXT_C_HEADER,
};
pub mod resident;
pub mod seed_patches;
mod vectors;
const SWIFT_OPTIMIZATION: &str = "-Osize";
const SWIFT_FRAMEWORKS: &[&str] = &[
    "-framework",
    "UIKit",
    "-framework",
    "QuartzCore",
    "-framework",
    "Security",
];
const SWIFT_IMAGES: &[&str] = &["-Xcc", "-DIMAGES"];
const SWIFT_VECTORS: &[&str] = &["-Xcc", "-DVECTORS"];
const SWIFT_NATIVE_HINTS: &[&str] = &["-Xcc", "-DNATIVE_HINTS"];
const SWIFT_SCENE_ADMISSION: &[&str] = &["-Xcc", "-DSCENE_ADMISSION"];
const SWIFT_OBSERVATION: &[&str] = &["-D", "OBSERVATION"];
enum BuildAction<'a> {
    Compile,
    Link,
    LinkWithLaunchAudit(&'a Path),
    /// Link the product with a session archive of its own (LLP 1190 C8).
    LinkOwn(core_product::Own),
    /// Link that product again, with the host's launch mark compiled in.
    LinkObserved(core_product::Own),
    LinkOrigin,
    LinkOriginProbe(origin_product::Probe<'a>),
    #[cfg(test)]
    OriginLinkSeed {
        origin: bool,
        out: &'a Path,
        edit: &'a origin_product_tests::LinkEdit<'a>,
    },
    LinkImageFieldProbe,
    LinkScrollOnlyAutomationSeed,
    RecordSwift {
        selection: &'a mut String,
        archive: Option<&'a Path>,
    },
    PrepareAndLink(fn(bool) -> Result<PathBuf>),
}

pub(crate) fn build_preparing(
    options: Options,
    source: &Path,
    prebuild: fn(bool) -> Result<PathBuf>,
) -> Result<Product> {
    let action = BuildAction::PrepareAndLink(prebuild);
    app_product_at(options, ("hello", source), true, false, None, action, None)
}

fn app_product_at(
    options: Options,
    source: (&str, &Path),
    transport: bool,
    unused: bool,
    resident: Option<(&str, &Path, ResidentKind)>,
    action: BuildAction<'_>,
    selected_canvas: Option<&canvas::CanvasProduct>,
) -> Result<Product> {
    build_at(
        options,
        source,
        transport,
        unused,
        resident,
        action,
        selected_canvas,
    )?
    .ok_or_else(|| "product build ended before linking".into())
}

fn build_at(
    options: Options,
    (app, source): (&str, &Path),
    transport: bool,
    unused: bool,
    resident: Option<(&str, &Path, ResidentKind)>,
    action: BuildAction<'_>,
    selected_canvas: Option<&canvas::CanvasProduct>,
) -> Result<Option<Product>> {
    let compile_only = matches!(action, BuildAction::Compile);
    let mut own = core_product::Selected::of(&action);
    let probe = match action {
        BuildAction::LinkOriginProbe(source) => Some(source),
        _ => None,
    };
    let qualify_origin = matches!(action, BuildAction::LinkOrigin) || probe.is_some();
    #[cfg(test)]
    let qualify_origin =
        qualify_origin || matches!(action, BuildAction::OriginLinkSeed { origin: true, .. });
    let unpublished = compile_only || options.reference || own.is_some();
    let app_dir = source
        .parent()
        .ok_or("app source needs a parent directory")?;
    let manifest = contract::Manifest::read(app_dir)?;
    let launch_link = launch_link(&manifest.json)?;
    let app_worlds = worlds(&manifest.json)?;
    let Options {
        simulator,
        development,
        reference,
    } = options;
    let platform = if simulator { "simulator" } else { "device" };
    let flavor = if development {
        "development"
    } else {
        "release"
    };
    let mut standalone_drawers = Vec::new();
    let mut origin = None;
    let compiled = if reference {
        None
    } else {
        let tool = "exact-apple-tool";
        let fix = ["cargo", "run", "-p", tool, "--", "build", platform];
        let target = match action {
            _ if resident.is_some() => origin::Target::Resident,
            BuildAction::LinkOwn(core_product::Own::Core | core_product::Own::DynamicCore)
            | BuildAction::LinkObserved(core_product::Own::Core) => origin::Target::Core,
            _ => origin::Target::Standalone(app_dir, compile_only),
        };
        let (compiled, selected) =
            origin::compile_for_build(source, target, qualify_origin, |errors| {
                Failure::compilation_refusals(errors, &fix)
            })?;
        if qualify_origin && selected.is_none() {
            return Err("origin qualification requires a collection envelope".into());
        }
        origin = selected;
        let bytes = compiled.0.encode();
        let has_ibex_carrier = app_dir.join("app.ibc").is_file();
        if has_ibex_carrier && origin.is_some() {
            return Err(Failure::finding(
                "iOS origin and account-origin products do not carry `app.ibc` yet; remove `app.ibc` or build without an origin collection.",
                &fix,
            ));
        }
        if !development && !has_ibex_carrier {
            let sources = crate::selection::app_sources(&bytes)?;
            if !sources.is_empty() {
                return Err(Failure::finding(
                    format!(
                        "iOS release cannot answer app-source calls from {}. Bundle app.ibc beside app.contract or build without app sources.",
                        sources.join(", ")
                    ),
                    &fix,
                ));
            }
        } else if resident.is_none() && !has_ibex_carrier {
            let sources = crate::selection::app_sources(&bytes)?;
            if !sources.is_empty() {
                return Err(Failure::finding(
                    format!(
                        "iOS standalone development cannot answer app-source calls from {}. Bundle app.ibc beside app.contract or open the app in a resident iOS session.",
                        sources.join(", ")
                    ),
                    &["exact", "open", "ios", "/"],
                ));
            }
        }
        let has_world = !app_worlds.is_empty();
        if has_world && resident.is_some() {
            return Err("resident iOS sessions cannot mount declared worlds; build a standalone iOS app instead".into());
        }
        if has_world && !reference {
            own.set_worlds(true);
        }
        // Before the kind refusals: this one names each canvas and its surface.
        if selected_canvas.is_none() && !has_world {
            standalone_drawers = crate::selection::app_canvas(&compiled.0, app_dir, compile_only)?;
        }
        let has_canvas = selected_canvas.is_some() || !standalone_drawers.is_empty();
        if !has_canvas && !has_world {
            crate::recorded_canvas::check_plan(&compiled.0)
                .map_err(|error| Failure::finding(error, &fix))?;
        }
        let mut refusals = crate::selection::kind_refusals(&compiled.0, has_canvas || has_world);
        if has_canvas && crate::selection::native(&compiled.0, "Svg") {
            refusals.push(
                "this Canvas 2D catalogue has no Svg companion; separate those compositions".into(),
            );
        }
        if has_canvas && exact_core_link::plan_uses_material(&compiled.0) {
            refusals.push(
                "plans combining Canvas and native glass/materials are not yet supported on Apple"
                    .into(),
            );
        }
        if has_canvas && exact_core_link::plan_uses_video(&compiled.0) {
            refusals
                .push("plans combining Canvas and <video> are not yet supported on Apple".into());
        }
        let tier2_promotions = if resident.is_none() && !reference {
            crate::selection::tier2_text_promotions(&compiled.0)
        } else {
            Vec::new()
        };
        if !tier2_promotions.is_empty() && !own.is_tier2() {
            if origin.is_some() || has_canvas {
                let kind = if origin.is_some() { "origin" } else { "Canvas" };
                refusals.push(format!(
                    "{} ({kind} products do not link Tier-2 text archives yet)",
                    crate::selection::format_tier2_promotion_diagnostic(&tier2_promotions)
                ));
            } else if own.promote_tier2() {
                eprintln!(
                    "exact-apple-tool: {}",
                    crate::selection::format_tier2_promotion_diagnostic(&tier2_promotions)
                );
            }
        }
        let styles = crate::selection::style_refusals_for_tier(&compiled.0, own.is_tier2());
        if !styles.is_empty() {
            let names: Vec<_> = styles
                .iter()
                .map(|(node, name)| format!("{name} on plan node {node}"))
                .collect();
            refusals.push(format!(
                "{}; remove those styles or add their scene and applier translation",
                names.join(", ")
            ));
        }
        if !refusals.is_empty() {
            return Err(Failure::finding(
                format!("UIKit cannot present {}", refusals.join(". ")),
                &fix,
            ));
        }
        if resident.is_none() && !reference {
            let with_images = exact_core_link::plan_uses_images(&compiled.0)
                || crate::selection::native(&compiled.0, "Image");
            exact_core_link::admit_ios(&compiled.0, with_images).map_err(|e| {
                Failure::finding(format!("iOS core engine cannot admit plan: {e}"), &fix)
            })?;
        }
        let vector_data = (!has_canvas
            && (resident.is_some() || crate::selection::native(&compiled.0, "Svg")))
        .then(|| exact_vector::bake(&compiled.0))
        .transpose()?;
        Some((compiled, bytes, vector_data))
    };
    let prepared = match action {
        BuildAction::PrepareAndLink(prebuild)
            if !reference && standalone_drawers.is_empty() && !own.is_tier2() =>
        {
            Some(prebuild(simulator)?)
        }
        _ => None,
    };
    let app = if reference { "reference" } else { app };
    let observed = simulator || own.observed();
    let archive_root = if unpublished
        || own.is_some()
        || origin.is_some()
        || resident.is_some()
        || !standalone_drawers.is_empty()
        || app_dir.join("app.ibc").is_file()
        || compiled.as_ref().is_some_and(|((plan, _), _, _)| {
            swift_hooks::plan_uses_gestures(plan) || swift_hooks::plan_uses_reorder(plan)
        }) {
        root().join("target/skelios")
    } else if let Some(directory) = prepared {
        directory
    } else {
        catalogue::read(simulator)?
    };
    let appearance_acceptance = (development || simulator) && app == "apple-appearance";
    let accessibility_fixture = matches!(app, "product-tabs" | "hidden-row-access");
    let notes_checks = development && app == "notes" && resident.is_none();
    let captured_input_checks = simulator
        && matches!(
            app,
            "apple-list-captured-inputs" | "apple-image-captured-inputs"
        )
        && resident.is_none();
    let list_checks = (app == "apple-list-captured-inputs"
        || (development || simulator) && matches!(app, "apple-list" | "apple-list-loopback"))
        && resident.is_none();
    let engine = if origin.is_some() {
        "-origin"
    } else {
        own.suffix()
    };
    let name = probe.map_or_else(
        || format!("{platform}-{app}{engine}-{flavor}"),
        |probe| format!("{platform}-{app}{engine}-{flavor}-probe-{}", probe.name),
    );
    let matrix = compile_only.then(|| product_directory("compile-only"));
    let out = resident
        .map(|(_, out, _)| out.to_path_buf())
        .or_else(|| matrix.as_ref().map(|root| root.join(&name)))
        .unwrap_or_else(|| product_directory(&name));
    #[cfg(test)]
    let out = match &action {
        BuildAction::OriginLinkSeed { out, .. } => out.to_path_buf(),
        _ => out,
    };
    let swift_cache_root = matrix.as_deref().unwrap_or(&out);
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let bundle = out.join("Hello.app");
    fs::create_dir_all(&bundle).map_err(|e| e.to_string())?;
    let (sdk_name, triple) = match simulator {
        true => ("iphonesimulator", prebuilt::TRIPLE),
        false => ("iphoneos", "arm64-apple-ios16.0"),
    };
    let sdk = sdk_tool("xcrun", &strings(&["--sdk", sdk_name, "--show-sdk-path"]))?;
    let identifier = format!(
        "org.exact.skeleton.{app}{engine}.{flavor}{}",
        resident
            .map(|(id, _, _)| format!(".{id}"))
            .unwrap_or_default()
    );
    let identifier = probe.map_or(identifier.clone(), |probe| {
        format!("{identifier}.probe.{}", probe.name)
    });
    let executable = bundle.join("Hello");
    let (
        mut navigation,
        mut appearance,
        mut heading,
        mut button,
        mut field,
        mut scroll,
        mut reports,
        mut clock,
        mut text_styles,
        mut images,
        mut accessibility,
    ) = (
        false, false, false, false, false, false, false, false, false, false, false,
    );
    let (mut test_identifiers, mut accessibility_hidden, mut prompt_fields) = (false, false, false);
    let (mut vectors, mut delivery_json, mut sdui, mut auth) = (false, None, false, None);
    let mut video = false;
    let mut native_views = false;
    let mut select_control = false;
    let mut form_controls = false;
    let mut material = false;
    let mut box_shadow = false;
    let mut transform = false;
    let mut native_tab_bar = false;
    let mut custom_fonts = false;
    let mut app_fonts: Vec<String> = Vec::new();
    let (mut field_policy, mut field_input, mut field_keys, mut hover) =
        (false, false, false, false);
    let mut field_change = false;
    let mut image_reports = false;
    let (mut box_paint, mut routed_paint) = (false, false);
    let dynamic_core = own.is_dynamic_core();
    let mut typography = resident.is_some() || dynamic_core;
    let mut input_catalogue = false;
    let mut request_catalogue = false;
    let mut selected_inputs = None;
    let (mut dialog_commands, mut back_guards) = (false, false);
    let mut native_hints = resident.is_some() || !standalone_drawers.is_empty();
    let mut document_head = resident.is_some();
    let mut landmarks = resident.is_some();
    let mut status_announcements = false;
    let mut authored_inert = false;
    let mut colour_scopes = resident.is_some();
    let mut image_control_hit = false;
    let mut scene_admission = resident.is_some();
    let mut alerts = resident.is_some();
    let mut visual_effects = resident.is_some();
    let mut snap = resident.is_some();
    let mut nav_chrome = resident.is_some();
    let mut hrefs = resident.is_some();
    let mut viewport = resident.is_some();
    let mut gestures = false;
    let mut ibex_carrier = false;
    let mut companion = false;
    let navigation_acceptance = simulator
        && (matches!(
            app,
            "apple-navigation" | "navigation-inset-work" | "navigation-controls"
        ) || app.starts_with("navigation-late-scroll-"));
    let scene_admission_acceptance = simulator && app == "scene-admission";
    let nested_paging_fixture = simulator
        && matches!(
            app,
            "nested-paging" | "nested-paging-direct" | "nested-paging-placements"
        );
    let dialog_access_fixture =
        simulator && ["dialog-access", "sheet-access", "nested-sheet-access"].contains(&app);
    let nav_pop_acceptance = simulator && (app == "phase-urls" || app.starts_with("phase-urls-"));
    let native_callback_acceptance =
        simulator && (app == "native-callbacks" || app.starts_with("native-callbacks-"));
    let mut has_acceptance = false;
    let standalone_canvas = if standalone_drawers.is_empty() {
        None
    } else {
        let ((plan, _), _, _) = compiled.as_ref().expect("Canvas plan");
        Some(canvas::prepare(
            app_dir,
            &out,
            options,
            standalone_drawers,
            ResidentKind::Canvas,
            false,
            plan,
        )?)
    };
    let canvas_product = selected_canvas.or(standalone_canvas.as_ref());
    let canvas = canvas_product.is_some();
    let canvas_images = canvas_product.is_some_and(|product| product.images);
    let canvas_field_events = canvas_product.is_some_and(|product| product.field_events);
    if let Some(canvas) = canvas_product {
        fs::write(
            bundle.join("canvas-drawers.json"),
            serde_json::to_vec(&canvas.drawers).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
    }
    let mut sources = vec![root().join("apple/swift/App.swift")];
    let mut launch_marks = false;
    let mut multiple_scenes = false;
    let audit_launch = match action {
        BuildAction::LinkWithLaunchAudit(source) => Some(source),
        _ => None,
    };
    if let Some(((plan, map), bytes, vector_data)) = compiled {
        vectors = vector_data.is_some();
        sdui = crate::selection::sdui(&plan);
        if let Some(bytes) = vector_data {
            fs::write(bundle.join("vectors.bin"), bytes).map_err(|e| e.to_string())?;
            sources.push(root().join("apple/vectors/Host.swift"));
            if development && app.starts_with("apple-vectors") {
                sources.push(root().join("apple/tool/tests/vectors/Checks.swift"));
            }
        }
        images = canvas_images
            || !canvas && (resident.is_some() || crate::selection::native(&plan, "Image"));
        let uses_video = exact_core_link::plan_uses_video(&plan);
        if canvas && uses_video {
            return Err("plans combining Canvas and <video> are not yet supported on Apple".into());
        }
        video = !canvas && (resident.is_some() || uses_video);
        if video {
            sources.push(root().join("apple/video/VideoView.swift"));
        }
        let (has_native_views, app_native_sources) =
            native_views::select(&plan, app_dir, canvas, resident.is_some())?;
        native_views = has_native_views;
        if native_views {
            sources.push(root().join("apple/native-views/NativeViewHost.swift"));
            sources.extend(app_native_sources);
        }
        form_controls = !canvas
            && (resident.is_some() || dynamic_core || crate::selection::form_controls(&plan));
        if form_controls {
            sources.push(root().join("apple/swift/FormControls.swift"));
        }
        let uses_select = exact_core_link::plan_uses_select(&plan);
        select_control = !canvas && (resident.is_some() || dynamic_core || uses_select);
        if select_control {
            sources.push(root().join("apple/swift/Select.swift"));
        }
        let uses_material = exact_core_link::plan_uses_material(&plan);
        if canvas && uses_material {
            return Err(
                "plans combining Canvas and native glass/materials are not yet supported on Apple"
                    .into(),
            );
        }
        material = !canvas && (resident.is_some() || uses_material);
        if material {
            sources.push(root().join("apple/glass/GlassHost.swift"));
        }
        let uses_box_shadow = exact_core_link::plan_uses_box_shadow(&plan);
        box_shadow = !canvas && (resident.is_some() || uses_box_shadow);
        if box_shadow {
            sources.push(root().join("apple/shadow/BoxShadowHost.swift"));
        }
        let uses_transform = exact_core_link::plan_uses_translate(&plan);
        transform = !canvas && (resident.is_some() || uses_transform);
        if transform {
            sources.push(root().join("apple/transform/TransformHost.swift"));
        }
        let uses_native_tab_bar = exact_core_link::plan_uses_native_tab_bar(&plan);
        if canvas && uses_native_tab_bar {
            return Err(
                "plans combining Canvas and native UITabBarController are not yet supported on Apple"
                    .into(),
            );
        }
        native_tab_bar = !canvas && (resident.is_some() || uses_native_tab_bar);
        if native_tab_bar {
            sources.push(root().join("apple/tabs/TabBarHost.swift"));
        }
        app_fonts = exact_apple_stamp::plist::collect_bundled_fonts(app_dir, &plan);
        let uses_custom_fonts = !app_fonts.is_empty()
            || exact_core_link::plan_uses_custom_fonts(&plan)
            || exact_core_link::plan_uses_font_typography(&plan);
        custom_fonts = resident.is_some() || dynamic_core || uses_custom_fonts;
        if custom_fonts {
            sources.push(root().join("apple/fonts/FontsHost.swift"));
        }
        image_control_hit =
            images && (resident.is_some() || crate::selection::image_control_hit(&plan));
        accessibility =
            resident.is_some() || dynamic_core || crate::selection::accessibility(&plan);
        test_identifiers =
            resident.is_some() || dynamic_core || crate::selection::test_identifiers(&plan);
        visual_effects |= crate::selection::visual_effects(&plan);
        snap |= crate::selection::snap(&plan);
        if visual_effects {
            sources.push(root().join("apple/swift/NativeAppearance.swift"));
        }
        if snap {
            sources.push(root().join("apple/swift/Snap.swift"));
        }
        if appearance_acceptance {
            sources.push(root().join("apple/tool/tests/appearance/Checks.swift"));
        }
        document_head |= crate::selection::native(&plan, "Head");
        landmarks |= crate::selection::landmarks(&plan);
        colour_scopes |= crate::selection::colour_scopes(&plan);
        scene_admission = canvas || document_head || landmarks || colour_scopes;
        if colour_scopes {
            sources.push(root().join("apple/swift/ColourScopes.swift"));
        }
        if document_head {
            sources.push(root().join("apple/swift/Head.swift"));
        }
        hrefs |= crate::selection::hrefs(&plan);
        let fold_env = resident.is_some() || crate::selection::fold_env(&plan);
        viewport |= crate::selection::viewport(&plan) || fold_env;
        nav_chrome |= crate::selection::navigation_chrome(&plan) || native_tab_bar;
        if hrefs {
            sources.push(root().join("apple/swift/Href.swift"));
        }
        if viewport {
            sources.push(root().join("apple/swift/Viewport.swift"));
        }
        if fold_env {
            sources.push(root().join("apple/swift/FoldHost.swift"));
        }
        if nav_chrome {
            sources.push(root().join("apple/swift/Chrome.swift"));
        }
        if development && app == "apple-tabs" {
            sources.push(root().join("apple/tool/tests/navigation/Tabs.swift"));
        }
        if navigation_acceptance {
            sources.push(root().join("apple/tool/tests/navigation/Checks.swift"));
            sources.push(root().join("apple/tool/tests/navigation/LateScroll.swift"));
        }
        companion = !canvas && !own.is_core() && (images || vectors);
        let dialogs =
            captured_inputs::DialogEntries::for_plan(&plan, canvas, resident.is_some(), companion);
        (dialog_commands, back_guards) =
            dialogs.map_or((false, false), |dialog| (dialog.commands, dialog.guards));
        alerts |= dialog_commands || crate::selection::alerts(&plan);
        accessibility |= alerts;
        field = resident.is_some() || dynamic_core || crate::selection::native(&plan, "Field");
        let textarea =
            field && (resident.is_some() || dynamic_core || crate::selection::textarea(&plan));
        field_policy = resident.is_some() || crate::selection::field_policy(&plan);
        let resident_submit = resident.is_some() && !canvas;
        let field_submit = resident_submit
            || canvas_product.map_or_else(
                || crate::selection::field_submit(&plan),
                |canvas| canvas.field_submit,
            );
        if let Some(canvas) = canvas_product {
            accessibility_hidden = canvas.accessibility_hidden;
            status_announcements = canvas.status_announcements;
            authored_inert = canvas.authored_inert;
            prompt_fields = canvas.prompt_fields;
            field_change = canvas.field_change;
            field_keys = canvas.field_keys;
            hover = canvas.hover;
        } else {
            accessibility_hidden = dynamic_core || crate::selection::accessibility_hidden(&plan);
            status_announcements = crate::selection::status_announcements(&plan);
            authored_inert = prebuilt::authored_inert(&plan);
            prompt_fields = alerts && field && crate::selection::prompt_fields(&plan);
            field_change = resident.is_some()
                || crate::selection::field_handles(&plan, exact_plan::EventKind::Change);
            field_keys = resident.is_some()
                || crate::selection::field_handles(&plan, exact_plan::EventKind::Key);
            hover = resident.is_some()
                || plan
                    .handlers
                    .iter()
                    .any(|handler| handler.event == exact_plan::EventKind::Hover);
        }
        field_input = resident.is_some()
            || dynamic_core
            || field_change
            || crate::selection::field_handles(&plan, exact_plan::EventKind::Input);
        gestures = swift_hooks::plan_uses_gestures(&plan) || swift_hooks::plan_uses_reorder(&plan);
        own.set_gestures(gestures);
        let gesture_commits = swift_hooks::plan_uses_gesture_commits(&plan);
        if alerts
            || hrefs
            || canvas_field_events
            || field_keys
            || hover
            || gesture_commits
            || form_controls
            || native_views
        {
            sources.push(root().join("apple/swift/NativeInput.swift"));
        }
        native_hints |= crate::selection::native_hints(&plan)
            || scene_admission
            || alerts
            || visual_effects
            || snap
            || nav_chrome
            || hrefs
            || viewport
            || field_policy
            || hover
            || gestures
            || video
            || native_views
            || select_control
            || material
            || box_shadow
            || transform
            || native_tab_bar;
        if alerts {
            sources.push(root().join("apple/swift/Dialogs.swift"));
        }
        if (development || simulator) && app == "apple-alerts" {
            sources.push(root().join("apple/tool/tests/alerts/Checks.swift"));
        }
        typography |=
            crate::selection::typography(&plan) || native_hints || (own.is_core() && images);
        let every_row = resident.is_some() || (canvas && alerts && authored_inert);
        let ((mut header, mut registry), router) = if let Some(origin) = &origin {
            crate::selection::swift_origin_registry(&origin.envelope)?
        } else {
            let lists = resident.is_some() || crate::selection::reports(&plan);
            prebuilt::registry(every_row, lists, &bytes)?
        };
        navigation = router || dynamic_core;
        own.register(
            &plan,
            navigation,
            images,
            native_hints,
            scene_admission,
            &mut header,
            &mut registry,
        )?;
        multiple_scenes = publication::supports_multiple_scenes(&plan);
        appearance = canvas
            || (native_views && !plan.hatches.is_empty())
            || dynamic_core
            || colour_scopes
            || hover
            || material
            || box_shadow
            || transform
            || native_tab_bar
            || crate::selection::appearance(&plan);
        let plan_paints = crate::selection::emits_paint(&plan);
        box_paint = plan_paints || resident.is_some() || dynamic_core || notes_checks;
        routed_paint = navigation && (resident.is_some() || dynamic_core || plan_paints);
        text_styles = canvas
            || resident.is_some()
            || dynamic_core
            || crate::selection::text_styles(&plan)
            || typography;
        typography |= canvas;
        if text_styles {
            sources.extend(
                ["TextStyle", "TextMeasurement"]
                    .map(|name| root().join(format!("apple/swift/{name}.swift"))),
            );
            let sizing = if typography {
                "TextMeasureTypography"
            } else {
                "TextMeasureLabel"
            };
            sources.push(root().join(format!("apple/swift/{sizing}.swift")));
        }
        if typography {
            sources.push(root().join("apple/swift/Typography.swift"));
        }
        request_catalogue = resident.is_some() || {
            let links = crate::selection::required_links(&bytes)?;
            links.requests.is_some() || links.transport.is_some()
        };
        reports = resident.is_some() || dynamic_core || crate::selection::reports(&plan);
        scroll = resident.is_some() || dynamic_core || crate::selection::native(&plan, "Scroll");
        if origin.is_some() && !(text_styles && (scroll || reports)) {
            return Err(
                "origin qualification requires the captured styled scrolling constructor".into(),
            );
        }
        clock = resident.is_some() || dynamic_core || crate::selection::clock(&plan);
        image_reports = companion && resident.is_none() && reports;
        selected_inputs = if canvas {
            None
        } else if resident.is_some() || dynamic_core {
            Some(captured_inputs::CapturedInputs {
                clock: true,
                shown: true,
            })
        } else {
            captured_inputs::CapturedInputs::for_plan(
                &plan,
                clock,
                scroll || reports,
                companion,
                dialogs.is_some(),
            )
        };
        let worker_native_hints = native_hints && !uses_transform;
        let worker_engine = swift_hooks::worker_engine_enabled(
            reports,
            uses_transform,
            clock,
            own.is_core(),
            text_styles,
            navigation,
            worker_native_hints,
            field,
            app_dir.join("app.ibc").is_file(),
            own.is_tier2(),
            !app_worlds.is_empty(),
            development,
            simulator,
            app_dir,
        ) && resident.is_none()
            && origin.is_none()
            && !canvas
            && !companion
            && !viewport
            && !alerts
            && !hrefs
            && !gestures
            && !video
            && !native_views
            && !form_controls
            && !select_control
            && !material
            && !box_shadow
            && !native_tab_bar
            && !hover
            && !visual_effects
            && !snap
            && !nav_chrome
            && !field_policy
            && !crate::selection::native_hints(&plan)
            && !scene_admission
            && dialogs.is_none()
            && selected_inputs.is_some();
        if worker_engine {
            header += swift_hooks::WORKER_ENGINE_C_HEADER;
            sources.push(root().join("apple/worker/CoreTextMeasure.swift"));
        }
        own.emit_image_sizes(
            images,
            selected_inputs,
            worker_engine,
            &mut header,
            &mut registry,
        );
        input_catalogue = selected_inputs.is_some();
        if let Some(selected) = selected_inputs.filter(|_| origin.is_none()) {
            if !app_worlds.is_empty() {
                selected.emit_worlds(&mut header, &mut registry);
            }
            selected.emit(
                &mut header,
                &mut registry,
                captured_inputs::LinkSelection {
                    native: native_hints && !worker_engine,
                    reports,
                    development,
                    inspect: simulator,
                    companion,
                    accessible: accessibility,
                    navigation,
                    core_in_app: navigation && own.is_core(),
                    styled: text_styles,
                    worker: worker_engine,
                },
            );
        }
        if authored_inert && !accessibility {
            sources.push(root().join("apple/swift/Accessibility.swift"));
        }
        if test_identifiers {
            if origin.is_some() {
                origin_product::identifiers(&mut header, &mut registry);
            } else if let Some(selected) = selected_inputs {
                selected.emit_identifiers(&mut header, &mut registry, worker_engine);
            }
        }
        let mut create = match (resident.is_some(), selected_inputs, text_styles) {
            (true, _, true) => "exact_host_styled_session".to_owned(),
            (true, _, false) => "exact_host_session".to_owned(),
            (false, Some(selected), _) => {
                let prefix = if companion {
                    selected.image_prefix()
                } else {
                    selected.prefix()
                };
                let style = if text_styles { "_styled" } else { "" };
                let scroll = if scroll || reports { "_inputs" } else { "" };
                format!("{prefix}create{style}{scroll}")
            }
            (false, None, true) => "exact_session_create_styled".to_owned(),
            (false, None, false) => "exact_session_create".to_owned(),
        };
        if let Some(dialogs) = dialogs {
            dialogs.emit(&mut create, &mut header, &mut registry);
        }
        if captured_input_checks {
            sources.push(root().join("apple/tool/tests/list/CapturedChecks.swift"));
        }
        if list_checks {
            sources.push(root().join("apple/tool/tests/list/ListChecks.swift"));
            fs::write(bundle.join("fixtures.json"), list_fixtures(app_dir)?)
                .map_err(|e| e.to_string())?;
        }
        if images && development && app == "apple-images" {
            sources.push(root().join("apple/tool/tests/images/ProductChecks.swift"));
        }
        if companion {
            let (image_header, image_swift) = images::image_api()?;
            header += &image_header;
            registry += &image_swift;
        }
        if images {
            sources.extend(
                ["ImageLoader", "ImageView", "ImageHost"]
                    .map(|n| root().join(format!("apple/swift/{n}.swift"))),
            );
            sources.extend(
                ["ImageDecodeScheduler", "ImageDiskCache"]
                    .map(|n| root().join(format!("apple/image-pipeline/{n}.swift"))),
            );
        }
        if resident.is_none() && selected_inputs.is_some() && origin.is_none() && !worker_engine {
            let measure_type = if text_styles {
                "ExactStyledMeasure"
            } else {
                "ExactMeasure"
            };
            header += &format!(
                "void *{create}(const uint8_t *, size_t, uint64_t, float, float, float, {measure_type}, void *);\n"
            );
        }
        let measure = if text_styles {
            "measureStyledText"
        } else {
            "measureText"
        };
        match canvas_product {
            Some(canvas) => canvas.emit_clock(&mut header, &mut registry),
            None if origin.is_some() => {
                origin_product::startup(
                    &mut header,
                    &mut registry,
                    &mut sources,
                    simulator,
                    clock,
                    probe,
                    origin.as_ref().and_then(|origin| origin.account.as_deref()),
                );
            }
            None if worker_engine => {
                registry += "func createAppSession(_ b: UnsafePointer<UInt8>?, _ n: Int, _ id: UInt64, _ w: Float, _ h: Float, _ font: Float, _ openAtCreation: Bool = true) -> UnsafeMutableRawPointer? { exact_worker_create_styled_ctx_inputs(b, n, id, w, h, font, createWorkerCoreTextContext, dropWorkerCoreTextContext, measureWorkerCoreText, appLinks(openAtCreation)) }\n";
            }
            None => {
                registry += &swift_hooks::create_app_session(&create, measure, resident.is_some())
            }
        }
        heading = navigation || crate::selection::heading(&plan);
        button = resident.is_some() || dynamic_core || crate::selection::native(&plan, "Button");
        let scroll_touch =
            scroll && (button || hrefs || crate::selection::native(&plan, "Pressable"));
        if reports {
            sources.push(root().join("apple/swift/Reports.swift"));
            sources.push(root().join("apple/swift/RowRecycle.swift"));
        }
        if clock {
            sources.push(root().join("apple/swift/Wake.swift"));
        }
        if button || field || select_control || colour_scopes || hrefs {
            sources.push(root().join("apple/swift/Control.swift"));
        }
        if button {
            sources.push(root().join("apple/swift/Button.swift"));
        }
        if field {
            captured_inputs::emit_field_entries(
                &mut sources,
                &mut header,
                &mut registry,
                captured_inputs::FieldEntries {
                    origin: origin.as_ref().map(origin::Origin::view_prefix),
                    canvas,
                    selected: selected_inputs,
                    companion,
                    submit: field_submit,
                    completion: crate::selection::field_completion(&plan),
                    image_queue_probe: simulator
                        && matches!(action, BuildAction::LinkImageFieldProbe),
                    // The shared resident can mount a secure plan after linking.
                    secure: canvas_product.map_or_else(
                        || resident.is_some() || crate::selection::secure_field_text(&plan),
                        |product| product.secure_field,
                    ),
                    shown: (origin.is_none() && selected_inputs.is_some_and(|inputs| inputs.shown))
                        || canvas_field_events,
                },
            );
            if textarea {
                sources.push(root().join("apple/swift/TextArea.swift"));
            }
        }
        if field_keys {
            sources.push(root().join("apple/swift/FieldKeys.swift"));
        }
        if hover {
            sources.push(root().join("apple/swift/Hover.swift"));
        }
        captured_inputs::emit_installers(
            &mut header,
            &mut registry,
            canvas,
            resident_submit,
            [
                field_policy,
                field_submit,
                field_keys,
                hover,
                gesture_commits,
            ],
        );
        if development && app == "apple-fields" {
            sources.push(root().join("apple/tool/tests/fields/Checks.swift"));
        }
        if scroll_touch {
            sources.push(root().join("apple/swift/ScrollTouch.swift"));
        }
        if appearance {
            sources.push(root().join("apple/swift/Style.swift"));
        }
        if heading {
            sources.push(root().join("apple/swift/Heading.swift"));
        }
        if accessibility {
            fs::write(
                out.join("SceneAccessibility.swift"),
                if images {
                    exact_scene_images::ACCESSIBILITY_SWIFT
                } else {
                    exact_scene::ACCESSIBILITY_SWIFT
                },
            )
            .map_err(|e| e.to_string())?;
            sources.extend([
                out.join("SceneAccessibility.swift"),
                root().join("apple/swift/Accessibility.swift"),
            ]);
            if development && (accessibility_fixture || resident.is_some() && !canvas) {
                sources.extend(
                    ["Checks", "Reference", "Tree"]
                        .map(|n| root().join(format!("apple/tool/tests/accessibility/{n}.swift"))),
                );
            }
        }
        let image_accessibility_acceptance = simulator && images && accessibility && !canvas;
        if image_accessibility_acceptance {
            sources.push(root().join("apple/tool/tests/images/MixedChecks.swift"));
        }
        let (has_ibex, row_raster) = swift_hooks::attach_optional_bridges(
            app_dir,
            (gestures, reports, development, simulator),
            &root(),
            &mut header,
            &mut sources,
        );
        ibex_carrier = has_ibex;
        own.set_ibex_carrier(ibex_carrier);
        delivery_json = delivery::prepare(app_dir, &mut header, &mut sources)?;
        auth = auth::prepare(&manifest, &mut header, &mut sources)?;
        if test_identifiers {
            sources.push(root().join("apple/swift/TestIdentifiers.swift"));
        }
        let ordinary_resident = resident.is_some_and(|(_, _, kind)| !kind.draws());
        let mut hooks = swift_hooks::SwiftHooks {
            appearance,
            heading,
            text_styles,
            typography,
            button,
            field,
            field_input: field_input || resident.is_some_and(|(_, _, kind)| kind.draws()),
            field_keys,
            textarea,
            native_hints,
            vectors,
            hrefs,
            images,
            video,
            native_views,
            select_control,
            material,
            box_shadow,
            transform,
            native_tab_bar,
            custom_fonts,
            hover,
            visual_effects,
            document_head,
            test_identifiers,
            scene_content: navigation || alerts,
            scroll_only_automation_seed: matches!(
                action,
                BuildAction::LinkScrollOnlyAutomationSeed
            ),
            accessibility,
            colour_scopes,
            row_recycle: reports,
            row_raster,
            worker_engine,
            scroll,
            scroll_touch,
            viewport,
            fold_env,
            clock,
            alerts,
            captured_shown: ordinary_resident
                || (origin.is_none() && selected_inputs.is_some_and(|s| s.shown)),
            captured_clock: ordinary_resident
                || canvas_product.is_some_and(|c| c.clock)
                || (origin.is_none() && selected_inputs.is_some_and(|s| s.clock)),
            canvas,
            worlds: !app_worlds.is_empty(),
            world_surface: app_worlds.keys().next().cloned(),
            sdui,
            canvas_field_events,
            resident: resident.is_some(),
            development,
            observation: simulator || notes_checks,
            simulator_nav_walk: simulator && navigation && resident.is_none(),
            notes_acceptance: notes_checks,
            tabs_acceptance: development && app == "apple-tabs",
            navigation_acceptance,
            appearance_acceptance,
            alerts_acceptance: (development || simulator) && app == "apple-alerts",
            fields_acceptance: development && app == "apple-fields",
            image_acceptance: images && development && app == "apple-images",
            list_acceptance: list_checks,
            image_accessibility_acceptance,
            accessibility_acceptance: accessibility
                && development
                && (accessibility_fixture || (resident.is_some() && !canvas)),
            vector_acceptance: vectors && development && app.starts_with("apple-vectors"),
            scene_admission_acceptance,
            canvas_acceptance: canvas_product.is_some_and(|product| simulator && product.fixture),
            captured_input_acceptance: captured_input_checks,
            nested_paging_fixture,
            dialog_access_fixture,
            nav_pop_acceptance,
            native_callback_acceptance,
            ibex_carrier,
            gestures,
            gesture_commits,
            tier2_text: own.is_tier2(),
            tier2_stress_lab: own.has_tier2_stress_lab(),
            delivery: delivery::hooks(&delivery_json, &origin, probe),
            auth: auth.as_deref().map(auth::hooks),
            ..Default::default()
        };
        hooks.configure_window_hosts(
            &plan,
            navigation,
            navigation
                && canvas_product.is_none()
                && origin.is_none()
                && (selected_inputs.is_none() || own.is_core()),
            text_styles,
            development,
            dynamic_core,
        );
        has_acceptance = hooks.has_acceptance();
        hooks.emit(&mut registry);
        frame_health::attach(&manifest, &mut registry, &mut sources)?;
        if ibex_carrier {
            let names = contract::bundled_secret_names(app_dir);
            if !names.is_empty() {
                sources.push(root().join("apple/swift/BundledSecrets.swift"));
                registry += &format!("let bundledSecretNames: Set<String> = {names:?}\n");
            }
        }
        let transport = account_origin::transport(transport, origin.as_ref());
        let launch_transport =
            transport && resident.is_none() && (dynamic_core || !plan.fetches.is_empty());
        launch_marks = development && launch_transport;
        registry += &swift_hooks::launch_hooks(
            launch_marks,
            audit_launch.is_some(),
            launch_transport,
            origin.as_ref().is_some_and(|o| o.account.is_none()) && simulator,
            simulator,
        );
        fs::write(out.join("Links.h"), header).map_err(|e| e.to_string())?;
        fs::write(out.join("Links.swift"), registry).map_err(|e| e.to_string())?;
        sources.push(out.join("Links.swift"));
        if development {
            fs::write(
                bundle.join("hello.sites"),
                map.development_table(&bytes, resident.map(|_| app_dir).unwrap_or(&root()))?,
            )
            .map_err(|e| e.to_string())?;
            if resident.is_some() {
                fs::write(
                    bundle.join("hello.selections"),
                    map.selection_table(&bytes, app_dir)?,
                )
                .map_err(|e| e.to_string())?;
            }
        }
        images::refresh_assets(
            &bundle,
            app_dir,
            images || canvas || video || !app_fonts.is_empty(),
        )?;
        let stacks_file = bundle.join("font-stacks.json");
        if stacks_file.exists() {
            let _ = fs::remove_file(&stacks_file);
        }
        if let Some(stacks_json) = exact_apple_stamp::plist::serialize_custom_font_stacks(&plan) {
            fs::write(&stacks_file, stacks_json).map_err(|e| e.to_string())?;
        }
        delivery::stage_bundle_assets(
            &bundle,
            app_dir,
            delivery_json.as_deref(),
            origin.as_ref(),
            &bytes,
            ibex_carrier,
        )?;
        if app == "notes" {
            fs::write(bundle.join("fixtures.json"), "[]").map_err(|e| e.to_string())?;
        }
        let (scene_h, scene_swift) = scene_headers::scene_headers(
            scene_admission,
            vectors,
            native_hints,
            typography,
            images,
            own.is_tier2(),
        );
        fs::write(out.join("Scene.h"), scene_h).map_err(|e| e.to_string())?;
        fs::write(out.join("Scene.swift"), scene_swift).map_err(|e| e.to_string())?;
        if own.is_tier2() {
            fs::write(out.join("ExglWire.swift"), exact_scene::EXGL_SWIFT)
                .map_err(|e| e.to_string())?;
            sources.push(out.join("ExglWire.swift"));
        }
        if box_shadow {
            fs::write(out.join("ShadowWire.swift"), exact_scene::SHADOW_SWIFT)
                .map_err(|e| e.to_string())?;
            sources.push(out.join("ShadowWire.swift"));
        }
        sources.extend([
            out.join("Scene.swift"),
            root().join("apple/swift/Applier.swift"),
            root().join("apple/swift/ApplierTake.swift"),
            root().join("apple/swift/ApplierApply.swift"),
            root().join("apple/swift/Snapshot.swift"),
        ]);
        if transport {
            let carrier_prefix = if worker_engine {
                Some("exact_worker_")
            } else {
                selected_inputs.map(captured_inputs::CapturedInputs::prefix)
            };
            transport::select(
                &plan,
                &out,
                &sdk,
                triple,
                development,
                carrier_prefix,
                dynamic_core,
                &mut sources,
            )?;
        }
        swift_hooks::attach_navigation_hosts(
            navigation,
            !plan.route_splits.is_empty(),
            development,
            &root(),
            &mut sources,
        );
        swift_hooks::attach_development_sources(
            resident.is_some(),
            navigation_acceptance,
            development,
            notes_checks,
            app,
            &root(),
            &mut sources,
        );
    } else {
        sources.push(root().join("apple/swift/Reference.swift"));
    }
    publication::add_launch_sources(&mut sources, &out, options, launch_marks, audit_launch)?;
    swift_link::compile_and_link(
        &swift_link::SwiftLinkInputs {
            app,
            app_dir,
            out: &out,
            bundle: &bundle,
            executable: &executable,
            identifier: &identifier,
            sdk_name,
            sdk: &sdk,
            triple,
            swift_cache_root,
            archive_root: &archive_root,
            options,
            platform,
            flavor,
            compile_only,
            unused,
            observed,
            launch_marks,
            launch_link,
            notes_checks,
            multiple_scenes,
            resident,
            canvas_product,
            origin: origin.as_ref(),
            probe,
            selected_inputs,
            app_worlds: &app_worlds,
            delivery_json: delivery_json.as_deref(),
            auth: auth.as_deref(),
            own: &own,
            images,
            video,
            native_views,
            form_controls,
            select_control,
            material,
            box_shadow,
            transform,
            native_tab_bar,
            custom_fonts,
            app_fonts: &app_fonts,
            vectors,
            sdui,
            canvas,
            canvas_images,
            native_hints,
            scene_admission,
            field_change,
            has_acceptance,
            scroll,
            accessibility_hidden,
            reports,
            image_reports,
            clock,
            heading,
            button,
            field,
            field_policy,
            field_input,
            field_keys,
            hover,
            appearance,
            box_paint,
            text_styles,
            typography,
            alerts,
            dialog_commands,
            back_guards,
            prompt_fields,
            visual_effects,
            snap,
            nav_chrome,
            hrefs,
            viewport,
            document_head,
            landmarks,
            status_announcements,
            authored_inert,
            colour_scopes,
            image_control_hit,
            accessibility,
            test_identifiers,
            navigation,
            routed_paint,
            nested_paging_fixture,
            scene_admission_acceptance,
            dialog_access_fixture,
            nav_pop_acceptance,
            native_callback_acceptance,
            gestures,
            ibex_carrier,
            companion,
            input_catalogue,
            request_catalogue,
        },
        sources,
        action,
    )
}

#[path = "../../transport/build.rs"]
mod transport;
pub use transport::byte_specimens;

#[cfg(test)]
#[path = "launch_link_tests.rs"]
mod launch_link_tests;

#[cfg(test)]
mod origin_tests;

#[cfg(test)]
mod origin_product_tests;
