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

pub(crate) fn prepare_catalogue(simulator: bool) -> Result<PathBuf> {
    catalogue::prepare(simulator)
}
/// The optimized host inputs `input-check` reads, where Cargo put them.
pub fn prebuild_host() -> Result<HostInputs> {
    catalogue::prepare_host()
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
mod sdui;
mod world;
pub use canvas::typecheck_caltrain_canvas_inputs;
mod captured_inputs;
mod catalogue;
mod core_product;
pub use core_product::{
    build_app_core, build_app_core_from, build_app_core_seed, build_core, build_core_seed,
    build_observed_pair, build_tier2,
};
mod images;
mod origin;
mod origin_product;
pub use origin_product::{build as build_origin_product, build_probe as build_origin_probe};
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
mod swift_hooks;
pub use paths::build_scroll_only_automation_seed;
pub use publication::outcome;
use publication::{directory_bytes, launch_link, worlds};
#[cfg(test)]
use publication::{plist, plist_for_world};
pub use swift_hooks::emit_image_loader_hooks;
pub mod resident;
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
const FIELD_SUBMIT_KEY: &str = "ExactFieldSubmit";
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
            BuildAction::LinkOwn(core_product::Own::Core)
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
        if !development {
            let sources = crate::selection::app_sources(&bytes)?;
            if !sources.is_empty() {
                return Err(Failure::finding(
                    format!(
                        "iOS release cannot answer app-source calls from {}. Build a plan without app sources until a device carrier is available.",
                        sources.join(", ")
                    ),
                    &fix,
                ));
            }
        } else if resident.is_none() {
            let sources = crate::selection::app_sources(&bytes)?;
            if !sources.is_empty() {
                return Err(Failure::finding(
                    format!(
                        "iOS standalone development cannot answer app-source calls from {}. Open the app in a resident iOS session.",
                        sources.join(", ")
                    ),
                    &["exact", "open", "ios", "/"],
                ));
            }
        }
        let has_world = !app_worlds.is_empty();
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
        let styles = crate::selection::style_refusals(&compiled.0);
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
            return Err(format!("UIKit cannot present {}", refusals.join(". ")).into());
        }
        let vector_data = (!has_canvas
            && (resident.is_some() || crate::selection::native(&compiled.0, "Svg")))
        .then(|| exact_vector::bake(&compiled.0))
        .transpose()?;
        Some((compiled, bytes, vector_data))
    };
    let prepared = match action {
        BuildAction::PrepareAndLink(prebuild) if !reference && standalone_drawers.is_empty() => {
            Some(prebuild(simulator)?)
        }
        _ => None,
    };
    let app = if reference { "reference" } else { app };
    let observed = simulator || own.observed();
    let archive_root = if unpublished
        || origin.is_some()
        || resident.is_some()
        || !standalone_drawers.is_empty()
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
    let (mut field_policy, mut field_input, mut field_keys, mut hover) =
        (false, false, false, false);
    let mut field_change = false;
    let mut image_reports = false;
    let (mut box_paint, mut routed_paint) = (false, false);
    let mut typography = resident.is_some();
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
    let mut companion = false;
    let navigation_acceptance = simulator
        && (matches!(app, "apple-navigation" | "navigation-inset-work")
            || app.starts_with("navigation-late-scroll-"));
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
        image_control_hit =
            images && (resident.is_some() || crate::selection::image_control_hit(&plan));
        accessibility = resident.is_some() || crate::selection::accessibility(&plan);
        test_identifiers = resident.is_some() || crate::selection::test_identifiers(&plan);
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
        viewport |= crate::selection::viewport(&plan);
        nav_chrome |= crate::selection::navigation_chrome(&plan);
        if hrefs {
            sources.push(root().join("apple/swift/Href.swift"));
        }
        if viewport {
            sources.push(root().join("apple/swift/Viewport.swift"));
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
        companion = !canvas && !(own.is_core() && !vectors) && (images || vectors);
        let dialogs =
            captured_inputs::DialogEntries::for_plan(&plan, canvas, resident.is_some(), companion);
        (dialog_commands, back_guards) =
            dialogs.map_or((false, false), |dialog| (dialog.commands, dialog.guards));
        alerts |= dialog_commands || crate::selection::alerts(&plan);
        accessibility |= alerts;
        field = resident.is_some() || crate::selection::native(&plan, "Field");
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
            accessibility_hidden = crate::selection::accessibility_hidden(&plan);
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
            || field_change
            || crate::selection::field_handles(&plan, exact_plan::EventKind::Input);
        gestures = swift_hooks::plan_uses_gestures(&plan) || swift_hooks::plan_uses_reorder(&plan);
        let gesture_commits = swift_hooks::plan_uses_gesture_commits(&plan);
        if alerts || hrefs || canvas_field_events || field_keys || hover || gesture_commits {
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
            || gestures;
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
        own.set_worlds(!app_worlds.is_empty());
        own.register(
            &plan,
            router,
            images && !vectors,
            &mut header,
            &mut registry,
        )?;
        navigation = router;
        multiple_scenes = publication::supports_multiple_scenes(&plan);
        appearance = canvas || colour_scopes || hover || crate::selection::appearance(&plan);
        let plan_paints = crate::selection::emits_paint(&plan);
        box_paint = plan_paints || resident.is_some() || notes_checks;
        routed_paint = navigation && (resident.is_some() || plan_paints);
        text_styles =
            canvas || resident.is_some() || crate::selection::text_styles(&plan) || typography;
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
        reports = resident.is_some() || crate::selection::reports(&plan);
        scroll = resident.is_some() || crate::selection::native(&plan, "Scroll");
        if origin.is_some() && !(text_styles && (scroll || reports)) {
            return Err(
                "origin qualification requires the captured styled scrolling constructor".into(),
            );
        }
        clock = resident.is_some() || crate::selection::clock(&plan);
        image_reports = companion && resident.is_none() && reports;
        selected_inputs = if canvas {
            None
        } else if resident.is_some() {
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
        input_catalogue = selected_inputs.is_some();
        if let Some(selected) = selected_inputs.filter(|_| origin.is_none()) {
            if !app_worlds.is_empty() {
                selected.emit_worlds(&mut header, &mut registry);
            }
            selected.emit(
                &mut header,
                &mut registry,
                captured_inputs::LinkSelection {
                    native: native_hints,
                    reports,
                    development,
                    inspect: simulator,
                    companion,
                    accessible: accessibility,
                    navigation,
                    core_in_app: navigation && own.is_core(),
                    styled: text_styles,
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
                selected.emit_identifiers(&mut header, &mut registry);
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
        }
        if resident.is_none() && selected_inputs.is_some() && origin.is_none() {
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
            None => {
                registry += &swift_hooks::create_app_session(&create, measure, resident.is_some())
            }
        }
        heading = navigation || crate::selection::heading(&plan);
        button = resident.is_some() || crate::selection::native(&plan, "Button");
        let scroll_touch =
            scroll && (button || hrefs || crate::selection::native(&plan, "Pressable"));
        if reports {
            sources.push(root().join("apple/swift/Reports.swift"));
            sources.push(root().join("apple/swift/RowRecycle.swift"));
        }
        if clock {
            sources.push(root().join("apple/swift/Wake.swift"));
        }
        if button || field || colour_scopes || hrefs {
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
        let ibex_carrier = app_dir.join("app.ibc").is_file();
        swift_hooks::attach_optional_bridges(
            ibex_carrier,
            gestures,
            &root(),
            &mut header,
            &mut sources,
        );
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
            vectors,
            hrefs,
            images,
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
            scroll,
            scroll_touch,
            viewport,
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
        );
        has_acceptance = hooks.has_acceptance();
        hooks.emit(&mut registry);
        let transport = account_origin::transport(transport, origin.as_ref());
        let launch_transport = transport && resident.is_none() && !plan.fetches.is_empty();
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
        let assets = bundle.join("assets");
        if assets.is_dir() {
            fs::remove_dir_all(&assets).map_err(|e| e.to_string())?;
        }
        if (images || canvas) && app_dir.join("assets").is_dir() {
            images::copy_assets(&app_dir.join("assets"), &bundle.join("assets"))?;
        }
        delivery::write_bundle(&bundle, delivery_json.as_deref(), origin.as_ref(), &bytes)?;
        fs::write(bundle.join("hello.plan"), bytes).map_err(|e| e.to_string())?;
        if ibex_carrier {
            fs::copy(app_dir.join("app.ibc"), bundle.join("app.ibc")).map_err(|e| e.to_string())?;
        }
        if app == "notes" {
            fs::write(bundle.join("fixtures.json"), "[]").map_err(|e| e.to_string())?;
        }
        let (scene_h, scene_swift) = swift_hooks::scene_headers(
            scene_admission,
            vectors,
            native_hints,
            typography,
            images,
            own.is_tier2(),
        );
        fs::write(out.join("Scene.h"), scene_h).map_err(|e| e.to_string())?;
        fs::write(out.join("Scene.swift"), scene_swift).map_err(|e| e.to_string())?;
        sources.extend([
            out.join("Scene.swift"),
            root().join("apple/swift/Applier.swift"),
            root().join("apple/swift/ApplierTake.swift"),
            root().join("apple/swift/ApplierApply.swift"),
            root().join("apple/swift/Snapshot.swift"),
        ]);
        if transport {
            transport::select(
                &plan,
                &out,
                &sdk,
                triple,
                development,
                selected_inputs.map(captured_inputs::CapturedInputs::prefix),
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
    let bridge = if reference {
        "#include \"Clock.h\"\n"
    } else {
        "#include \"Session.h\"\n#include \"Links.h\"\n#include \"Clock.h\"\n"
    };
    let mut bridge = if resident.is_some() {
        format!(
            "{bridge}#include \"{}\"\n",
            root().join("apple/development/Host.h").display()
        )
    } else {
        bridge.into()
    };
    if resident.is_some_and(|(_, _, kind)| kind.calls()) {
        sources.push(root().join("apple/development/AppCalls.swift"));
        bridge += &format!(
            "#include \"{}\"\n",
            root().join("apple/development/AppCalls.h").display()
        );
    }
    if canvas {
        bridge += "#include \"Canvas.h\"\n";
        bridge += &canvas::header();
        if canvas_images {
            bridge += "bool exact_canvas_waiting_on_mount(const void *);\n";
            bridge += "bool exact_canvas_image_sizes(void *, const void *, const ExactSceneNaturalImageSize *, size_t, const uint8_t *, size_t);\n";
        }
        sources.extend(
            ["CanvasPublication", "CanvasView", "ResidentCanvas"]
                .map(|name| root().join(format!("apple/canvas/swift/{name}.swift"))),
        );
    }
    world::attach(
        &root(),
        &app_worlds,
        selected_inputs.is_some(),
        &mut bridge,
        &mut sources,
    );
    sdui::attach(&root(), sdui, &mut bridge, &mut sources);
    fs::write(out.join("Bridge.h"), bridge).map_err(|e| e.to_string())?;
    let mut args = strings(&[
        "--sdk",
        sdk_name,
        "swiftc",
        "-parse-as-library",
        SWIFT_OPTIMIZATION,
        "-whole-module-optimization",
        "-swift-version",
        "5",
        "-module-name",
        "ExactHello",
        "-sdk",
        &sdk,
        "-target",
        triple,
        "-import-objc-header",
    ]);
    args.push(out.join("Bridge.h").display().to_string());
    source_paths(&mut args, &out, &sdk);
    for directory in [out.clone(), root().join("apple/include")] {
        args.extend(["-I".into(), directory.display().to_string()]);
    }
    let ordinary_resident = resident.filter(|(_, _, kind)| !kind.draws());
    if let Some((_, _, kind)) = ordinary_resident {
        args.extend(prebuilt::Recipe::new(kind).ordinary_swift_flags());
    }
    if let Some(canvas) = canvas_product {
        args.extend(canvas.swift_input_flags());
        if simulator && canvas.fixture {
            args.extend(strings(&["-D", "CANVAS_ACCEPTANCE"]));
            sources.push(root().join("apple/tool/tests/canvas/ResidentPixels.swift"));
        }
        args.extend(strings(&["-D", "CANVAS"]));
        if development {
            args.extend(strings(&["-D", "CANVAS_DEVELOPMENT"]));
        }
    }
    if images && ordinary_resident.is_none() {
        args.extend(strings(SWIFT_IMAGES));
    }
    if vectors || sdui {
        if vectors && ordinary_resident.is_none() {
            args.extend(strings(SWIFT_VECTORS));
        }
        let archive = vectors::swift(&out, &sdk, triple, development, swift_cache_root)?;
        if !compile_only {
            args.push(archive.display().to_string());
        }
        args.extend(["-I".into(), out.display().to_string()]);
    }
    if native_hints && ordinary_resident.is_none() {
        args.extend(strings(SWIFT_NATIVE_HINTS));
    }
    if scene_admission && ordinary_resident.is_none() {
        args.extend(strings(SWIFT_SCENE_ADMISSION));
    }
    if field_change && ordinary_resident.is_none() {
        args.extend(strings(&["-D", "FIELD_CHANGE"]));
    }
    if !development {
        args.extend(strings(&["-Xfrontend", "-disable-reflection-metadata"]));
        if !compile_only {
            args.extend(strings(&["-Xlinker", "-no_function_starts"]));
        }
    }
    if let Some((_, _, kind)) = resident.filter(|(_, _, kind)| kind.draws()) {
        args.extend(
            canvas_product
                .expect("resident Canvas product")
                .resident_swift_defines(kind),
        );
    } else if ordinary_resident.is_none() {
        for (needed, flag) in [
            (scroll, "SCROLL"),
            (accessibility_hidden, "ACCESSIBILITY_HIDDEN"),
            (reports, "REPORTS"),
            (image_reports, "IMAGE_REPORTS"),
            (clock, "CLOCK"),
            (
                sources.iter().any(|p| p.ends_with("TransportHost.swift")),
                "TRANSPORT",
            ),
            (heading, "HEADING"),
            (button, "BUTTON"),
            (field, "FIELD"),
            (field_policy, "FIELD_POLICY"),
            (field_input, "FIELD_INPUT"),
            (field_keys, "FIELD_KEYS"),
            (hover, "HOVER"),
            (appearance, "APPEARANCE"),
            (box_paint, "BOX_PAINT"),
            (text_styles, "TEXT_STYLES"),
            (typography, "TYPOGRAPHY"),
            (native_hints, "NATIVE_HINTS"),
            (alerts, "ALERTS"),
            (dialog_commands, "DIALOG_COMMANDS"),
            (back_guards, "BACK_GUARDS"),
            (prompt_fields, "PROMPT_FIELDS"),
            (visual_effects, "VISUAL_STYLE"),
            (snap, "SNAP"),
            (nav_chrome, "NAV_CHROME"),
            (hrefs, "HREFS"),
            (viewport, "VIEWPORT"),
            (document_head, "DOCUMENT_HEAD"),
            (landmarks, "LANDMARKS"),
            (status_announcements, "STATUS_ANNOUNCEMENTS"),
            (authored_inert, "AUTHORED_INERT"),
            (colour_scopes, "COLOUR_SCOPES"),
            (development && app == "apple-tabs", "TABS_ACCEPTANCE"),
            (images, "IMAGES"),
            (image_control_hit, "IMAGE_CONTROL_HIT"),
            (vectors, "VECTORS"),
            (
                vectors && development && app.starts_with("apple-vectors"),
                "VECTOR_ACCEPTANCE",
            ),
            (accessibility, "ACCESSIBILITY"),
            (test_identifiers, "TEST_IDENTIFIERS"),
            (
                probe.is_some_and(|p| p.name == "counted"),
                "ORIGIN_ROW_REUSE",
            ),
            (navigation, "NAVIGATION"),
            (routed_paint, "ROUTED_PAINT"),
            (app == "notes", "NOTES"),
            (reference, "REFERENCE"),
            (development, "DEVELOPMENT"),
        ] {
            if needed {
                args.extend(strings(&["-D", flag]));
            }
        }
    }
    if ordinary_resident.is_none() && has_acceptance {
        args.extend(strings(&["-D", "ACCEPTANCE"]));
    }
    if let Some(selected) =
        selected_inputs.filter(|_| ordinary_resident.is_none() && origin.is_none())
    {
        args.extend(strings(&["-D", "CAPTURED_SESSION"]));
        if selected.clock {
            args.extend(strings(&["-D", "CAPTURED_CLOCK"]));
        }
        if selected.shown {
            args.extend(strings(&["-D", "CAPTURED_SHOWN"]));
        }
    }
    if observed || notes_checks {
        sources.push(root().join("apple/swift/Observation.swift"));
    }
    if simulator {
        if nested_paging_fixture {
            sources.extend(
                ["Witness.swift", "PlacementWitness.swift"]
                    .map(|file| root().join("apple/tool/tests/nested_paging").join(file)),
            );
        }
        if app == "scene-admission" || (canvas && development) {
            sources.push(root().join("apple/tool/tests/scene_admission/ScrollGeometry.swift"));
        }
        if scene_admission_acceptance {
            sources.push(root().join("apple/tool/tests/scene_admission/Read.swift"));
        }
        if dialog_access_fixture {
            sources.push(root().join("apple/tool/tests/dialog_access/Witness.swift"));
        }
        if navigation && resident.is_none() {
            let walk = root().join("apple/tool/tests/navigation");
            sources.extend([walk.join("Walk.swift"), walk.join("WalkFieldReturn.swift")]);
        }
        if nav_pop_acceptance {
            args.extend(strings(&["-D", "NAV_POP_ACCEPTANCE"]));
        }
        if native_callback_acceptance {
            sources.push(root().join("apple/tool/tests/navigation/NativeCallbacks.swift"));
            args.extend(strings(&["-D", "NATIVE_CALLBACK_ACCEPTANCE"]));
        }
    }
    if observed {
        if !reference {
            sources.push(root().join("apple/swift/AppliedTree.swift"));
        }
        args.extend(strings(SWIFT_OBSERVATION));
    }
    own.mark(&mut sources);
    if observed || notes_checks || launch_marks {
        let mut clock = strings(&[
            "--sdk",
            sdk_name,
            "clang",
            "-target",
            triple,
            "-isysroot",
            &sdk,
            "-Oz",
            "-c",
        ]);
        clock.extend([
            root().join("apple/swift/Clock.c").display().to_string(),
            "-I".into(),
            root().join("apple/include").display().to_string(),
            "-o".into(),
            out.join("Clock.o").display().to_string(),
        ]);
        run("xcrun", &clock)?;
        if !compile_only {
            args.push(out.join("Clock.o").display().to_string());
        }
    }
    prebuilt::status_observation(simulator, app, app_dir, &mut sources, &mut args);
    args.extend(
        sources
            .iter()
            .filter(|path| {
                !compile_only || path.extension().is_none_or(|extension| extension != "a")
            })
            .map(|path| path.display().to_string()),
    );
    let piece = if image_reports {
        "image_reports"
    } else if vectors && clock {
        "vectors"
    } else if companion {
        if clock {
            "images"
        } else {
            "images_shown"
        }
    } else if input_catalogue {
        if !clock {
            "shown"
        } else if typography && !native_hints && !own.is_core() {
            "images"
        } else {
            "inputs"
        }
    } else if request_catalogue {
        "transport"
    } else {
        "session"
    };
    if compile_only && !reference {
        captured_inputs::check_clock(clock, selected_inputs, piece, &args)?;
    }
    if compile_only {
        args.extend(strings(&["-emit-object", "-o"]));
        args.push(out.join("ExactHello.o").display().to_string());
        run_swift(&args, swift_cache_root)?;
        return Ok(None);
    }
    if let Some(canvas) = canvas_product {
        args.push(canvas.archive.display().to_string());
    } else if resident.is_some() {
        let BuildAction::RecordSwift {
            archive: Some(archive),
            ..
        } = &action
        else {
            return Err(
                "resident link needs its private archive; prepare the resident host".into(),
            );
        };
        args.push(archive.display().to_string());
    } else if !reference {
        let target = catalogue::target(simulator);
        let catalogue = swift_hooks::scene_catalogue(
            vectors,
            scene_admission,
            native_hints,
            typography,
            images,
        );
        let archive = if gestures {
            swift_hooks::gesture_session_archive(target, &catalogue, piece)?
        } else if let Some(origin) = &origin {
            let archive = origin_product::product_archive(
                &out,
                target,
                &catalogue,
                piece,
                (probe.is_some(), origin, clock),
            )?;
            origin_product::link(&mut args, (&bundle, &identifier, simulator), origin)?;
            archive
        } else {
            own.archive(&out, options, &archive_root, (&catalogue, target, piece))?
        };
        if !archive.is_file() {
            return Err(Failure::environment(format!(
                "missing archive for {target}; run exact-apple-tool prebuild {platform}"
            )));
        }
        args.push(archive.display().to_string());
        if unused {
            args.extend(
                [
                    transport::archive(&out, &sdk, triple, development)?,
                    archive.with_file_name("libexact_apple_transport.a"),
                ]
                .iter()
                .map(|p| p.display().to_string()),
            );
        }
    }
    // The deferred registry entry is private to standalone app construction.
    if !reference && resident.is_none() {
        for argument in ["-unexported_symbol", "_exact_links_create_deferred"] {
            args.extend(strings(&["-Xlinker", argument]));
        }
    }
    args.extend(strings(SWIFT_FRAMEWORKS));
    own.link_frameworks(&mut args);
    delivery::link(&mut args, delivery_json.is_some(), simulator)?;
    account_origin::link(&mut args, auth.is_some(), origin.as_ref(), simulator)?;
    world::link_if_selected(&root(), app_dir, &app_worlds, simulator, &out, &mut args)?;
    sdui::link_if_selected(&root(), sdui, simulator, &out, &mut args)?;
    args.push("-liconv".into());
    // LLP 1177.013: re-read on a new OS/device; withdraw below 15 ms paired saving,
    // above 5% unexplained first-commit image growth, or on changed byte/memory cost.
    // Other Apple platforms get no argument: the reading is an iPhone's.
    if launch_link {
        for argument in ["-needed_framework", "SafariServices"] {
            args.extend(strings(&["-Xlinker", argument]));
        }
    }
    if simulator && navigation && field && resident.is_none() {
        // The simulator field observer needs a generic stub for its optional delegate call.
        // Small selector stubs share that stub's binding.
        args.extend(strings(&["-Xlinker", "-objc_stubs_small"]));
    }
    args.extend(strings(&[
        "-Xlinker",
        "-dead_strip",
        "-Xlinker",
        "-no_adhoc_codesign",
        "-Xlinker",
        "-map",
        "-Xlinker",
    ]));
    // The linker's default UUID hashes the output, so it keeps the bytes reproducible;
    // dyld refuses to launch an executable without LC_UUID, on a phone and in the simulator.
    args.push(out.join("link.map").display().to_string());
    args.extend(["-o".into(), executable.display().to_string()]);
    #[cfg(test)]
    if let BuildAction::OriginLinkSeed { edit, .. } = &action {
        edit(&mut args)?;
    }
    run_swift(&args, &out)?;
    if let BuildAction::RecordSwift { selection, .. } = action {
        *selection = prebuilt::swift_flag_selection(&args);
    }
    let symbols = run("xcrun", &["nm".into(), executable.display().to_string()])?;
    fs::write(out.join("symbols.txt"), &symbols).map_err(|e| e.to_string())?;
    let binary = fs::read(&executable).map_err(|e| e.to_string())?;
    let image_roots = crate::selection::image_roots(&symbols);
    if !images && !vectors && !image_roots.is_empty() {
        return Err(format!("an app without images reaches {image_roots:?}; select the image catalogue and Swift sources by use").into());
    }
    let holds = |text: &str| binary.windows(text.len()).any(|w| w == text.as_bytes());
    // The self-open is a development instrument and the event log a simulator one. Each marker
    // must be in the build that has the instrument, so that its absence elsewhere is evidence.
    // UIKit's protocol metadata names sceneDidBecomeActive in every build, so the handler is
    // looked for among the symbols; Swift keeps strings of up to 15 bytes in code, so the
    // markers are longer strings and the property's metadata name.
    let sites_symbol = selected_inputs.map_or_else(
        || "exact_session_development_sites".to_owned(),
        |selected| format!("{}development_sites", selected.prefix()),
    );
    let sites_linked = if development {
        symbols.contains(&sites_symbol)
    } else {
        symbols
            .lines()
            .any(|line| line.ends_with("_development_sites"))
    };
    let markers = [
        (
            "exact_host_create",
            symbols.contains("exact_host_create"),
            resident.is_some(),
        ),
        ("--open-own-url", holds("--open-own-url"), development),
        ("ownURL", holds("ownURL"), development),
        ("org.exact.launch", holds("org.exact.launch"), launch_marks),
        (
            sites_symbol.as_str(),
            sites_linked,
            development && !reference,
        ),
        (
            "accessibility automation entry unavailable",
            holds("accessibility automation entry unavailable"),
            notes_checks,
        ),
        (
            "revisionWork",
            !reference && symbols.contains("revisionWork"),
            development && !reference,
        ),
        (
            "sceneDidBecomeActive",
            symbols.contains("sceneDidBecomeActive"),
            development,
        ),
        ("org.exact.skeleton", holds("org.exact.skeleton"), observed),
        (
            "exact-launch-mark",
            holds("exact-launch-mark"),
            own.observed(),
        ),
    ];
    publication::check_executable_markers(flavor, platform, &markers)?;
    run("xcrun", &["strip".into(), executable.display().to_string()])?;
    let plist = own.named(publication::plist_for_app(
        &identifier,
        images,
        !app_worlds.is_empty(),
        multiple_scenes,
    ));
    fs::write(bundle.join("Info.plist"), plist).map_err(|e| e.to_string())?;
    if simulator {
        run(
            "/usr/bin/codesign",
            &[
                "--force".into(),
                "--sign".into(),
                "-".into(),
                bundle.display().to_string(),
            ],
        )?;
    }
    Ok(Some(publication::record_product(
        &out, bundle, executable, identifier,
    )?))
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
