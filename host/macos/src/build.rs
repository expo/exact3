//! Core-product selection, Swift compilation, and atomic `.app` assembly for macOS (`LLP 1252` D1).

pub use crate::links::emit_links;
use crate::{plist::render_info_plist_with_fonts, MacosAppConfig, MacosBuildOptions, MacosProduct};
use exact_apple_tool::{
    build::{
        build_target_core_archive, build_target_dynamic_core_archive, build_target_origin_archive,
        build_target_world_archive, core_archive_recipe, scene_catalogue, scene_headers,
        CapturedInputs, CoreArchivePlan,
    },
    root, run_swift, sdk_tool, selection, strings,
};
use exact_plan::Plan;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// Resolved single-archive build selection for a macOS Core product (`P11`).
#[derive(Clone, Debug)]
pub struct SelectedPlan {
    pub archive_plan: CoreArchivePlan,
    pub typography: bool,
    pub custom_fonts: bool,
    pub native_hints: bool,
    pub scene_admission: bool,
    pub appearance: bool,
    pub visual_effects: bool,
    pub snap: bool,
    pub scroll: bool,
    pub field: bool,
    pub textarea: bool,
    pub vectors: bool,
    pub transport: bool,
    pub clock: bool,
    pub heading: bool,
    pub test_identifiers: bool,
    pub router: bool,
    pub menus: bool,
    pub dialogs: bool,
    pub dialog_commands: bool,
    pub nav_chrome: bool,
    pub hrefs: bool,
    pub material: bool,
    pub box_shadow: bool,
    pub hover: bool,
    pub field_keys: bool,
    pub video: bool,
    pub worlds: bool,
    pub origin: bool,
    pub captured: Option<CapturedInputs>,
    pub styled_measure: bool,
    pub no_std: bool,
    pub tier2: bool,
}

/// Target triple for native Apple Silicon / Intel macOS builds.
pub fn macos_target_triple() -> &'static str {
    if cfg!(target_arch = "x86_64") {
        "x86_64-apple-darwin"
    } else {
        "aarch64-apple-darwin"
    }
}

/// Swift target triple for `xcrun --sdk macosx swiftc`.
pub fn swift_target_triple(minimum_os: &str) -> String {
    let arch = if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else {
        "arm64"
    };
    format!("{arch}-apple-macos{minimum_os}")
}

/// Select the single staticlib archive, scene catalogue, and Swift feature flags for `plan`.
pub fn select_for_plan(plan: &Plan, config: &MacosAppConfig, release: bool) -> SelectedPlan {
    let vectors = selection::native(plan, "Svg");
    // `scene_headers(..., vectors=true, ...)` always selects `exact_scene_images::VECTORS_*`
    // headers which include `Images`/`Imagery` tables (2 table ordinals). Keep Rust's
    // `exact_canvas_images` cfg aligned whenever `vectors` is enabled so `SceneTable` and
    // `SceneArray` discriminants never drift between Rust and Swift (`Wave 3b Bug #1`).
    let images = selection::native(plan, "Image") || vectors;
    let custom_fonts = exact_core_link::plan_uses_custom_fonts(plan);
    let typography =
        selection::typography(plan) || exact_core_link::plan_uses_font_typography(plan);
    let scene_admission = selection::native(plan, "Head")
        || selection::landmarks(plan)
        || selection::colour_scopes(plan);
    let appearance = selection::appearance(plan);
    let visual_effects = selection::visual_effects(plan);
    let snap = selection::snap(plan);
    let dialog_commands = exact_core_link::dialog_commands_required(plan);
    let dialogs = selection::alerts(plan) || dialog_commands;
    let nav_chrome = selection::navigation_chrome(plan);
    let hrefs = selection::hrefs(plan);
    let material = exact_core_link::plan_uses_material(plan);
    let box_shadow = exact_core_link::plan_uses_box_shadow(plan);
    let video = exact_core_link::plan_uses_video(plan);
    let viewport = selection::viewport(plan);
    let hover = plan
        .handlers
        .iter()
        .any(|h| h.event == exact_plan::EventKind::Hover);
    let field_keys = plan.handlers.iter().any(|h| {
        matches!(
            h.event,
            exact_plan::EventKind::Key | exact_plan::EventKind::Focus | exact_plan::EventKind::Blur
        )
    });
    // Also include `input type="password"` fields (static or dynamic) so `FieldHints.secure`
    // is always linked and password fields never leak plaintext when an app has no placeholders
    // or other field hints (`Wave 6a B8`).
    let has_secure_field = plan.nodes.iter().any(|n| {
        n.node_type == exact_schema::NodeType::TextInput as u8
            && n.bindings.iter().any(|id| {
                let b = plan.binding(id);
                b.kind == exact_plan::BindingKind::Prop
                    && exact_schema::PropId::from_wire(b.id) == Some(exact_schema::PropId::Type)
            })
    });
    let menus = plan.nodes.iter().any(|n| {
        n.bindings.iter().any(|id| {
            let b = plan.binding(id);
            b.kind == exact_plan::BindingKind::Prop
                && matches!(
                    exact_schema::PropId::from_wire(b.id),
                    Some(
                        exact_schema::PropId::MenuPlacement
                            | exact_schema::PropId::AccessibilityKeyShortcuts
                    )
                )
        })
    });
    let native_hints = selection::native_hints(plan)
        || has_secure_field
        || menus
        || scene_admission
        || dialogs
        || visual_effects
        || snap
        || nav_chrome
        || hrefs
        || material
        || box_shadow
        || video
        || viewport
        || hover
        || field_keys;
    let scroll = selection::native(plan, "Scroll");
    let field = selection::native(plan, "Field");
    let textarea = selection::textarea(plan);
    let tier2 = selection::needs_tier2_text(plan);
    let heading = selection::heading(plan);
    let test_identifiers = selection::test_identifiers(plan);
    let router = plan.router.is_some();
    let clock = selection::clock(plan);
    let captured = CapturedInputs::for_plan(
        plan,
        clock || dialog_commands,
        scroll,
        false,
        dialogs || hover || field_keys || hrefs,
    );
    let transport = !plan.fetches.is_empty();
    let piece = match captured {
        Some(c) if c.clock || scroll || hover || field_keys || dialog_commands => "inputs",
        Some(_) => "shown",
        None if transport => "transport",
        None => "session",
    };
    let catalogue = scene_catalogue(vectors, scene_admission, native_hints, typography, images);
    let development = !release;
    let no_std = !development
        && !images
        && !vectors
        && !tier2
        && !custom_fonts
        && catalogue == "rust"
        && piece == "session";
    let styled_measure = !no_std;
    let archive_plan = CoreArchivePlan {
        target: macos_target_triple().to_owned(),
        deployment_target: Some(config.minimum_os.clone()),
        development,
        catalogue,
        piece: piece.to_owned(),
        images,
        worlds: false,
        tier2,
        gestures: false,
        tier2_stress_lab: false,
        literal_colours: true,
    };
    SelectedPlan {
        archive_plan,
        typography,
        custom_fonts,
        native_hints,
        scene_admission,
        appearance,
        visual_effects,
        snap,
        scroll,
        field,
        textarea,
        vectors,
        transport,
        clock,
        heading,
        test_identifiers,
        router,
        menus,
        dialogs,
        dialog_commands,
        nav_chrome,
        hrefs,
        material,
        box_shadow,
        hover,
        field_keys,
        video,
        worlds: false,
        origin: false,
        captured,
        styled_measure,
        no_std,
        tier2,
    }
}

/// Compile `app_dir/app.contract`, returning either an ordinary plan or a local-first Origin
/// collection envelope (`apps/notebook`, `LLP 1172.026.006`).
pub fn compile_app_or_origin(app_dir: &Path) -> Result<(Plan, Vec<u8>, Option<Vec<u8>>), String> {
    let entry = app_dir.join("app.contract");
    if !entry.is_file() {
        return Err(format!(
            "missing {}; run `exact build macos` in a Contract app directory",
            entry.display()
        ));
    }
    match contract::compile_path_ported_for_target(&entry, "ios")
        .map_err(|errs| format!("compile {}: {errs:?}", entry.display()))?
    {
        contract::PortCompiled::Ordinary(plan, _) => {
            let bytes = plan.encode();
            Ok((plan, bytes, None))
        }
        contract::PortCompiled::Collection(coll) => {
            let envelope = exact_plan::collection::CollectionPlan::encode(
                coll.plan.plan(),
                std::slice::from_ref(coll.plan.declaration()),
            )
            .map_err(|e| format!("encode origin envelope: {e}"))?;
            let plan = coll.plan.into_plan();
            let bytes = plan.encode();
            Ok((plan, bytes, Some(envelope)))
        }
    }
}

/// Compile `app_dir/app.contract` (resolving sibling `.forma` / `.contract` files via `contract`).
pub fn compile_app_plan(app_dir: &Path) -> Result<(Plan, Vec<u8>), String> {
    let (plan, bytes, _) = compile_app_or_origin(app_dir)?;
    Ok((plan, bytes))
}

fn sha256_hex(bytes: &[u8]) -> String {
    sha256(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity((data.len() + 9 + 63) & !63);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn directory_bytes(path: &Path) -> std::io::Result<u64> {
    let mut total = 0;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if meta.is_dir() {
            total += directory_bytes(&entry.path())?;
        } else {
            total += meta.len();
        }
    }
    Ok(total)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    if !src.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(dst).map_err(|e| format!("create {}: {e}", dst.display()))?;
    for entry in fs::read_dir(src).map_err(|e| format!("read {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else {
            if target.exists() {
                // Unlink before copying so codesign vnodes never collide (`Exact2 Trap 33`).
                let _ = fs::remove_file(&target);
            }
            fs::copy(&path, &target)
                .map_err(|e| format!("copy {} -> {}: {e}", path.display(), target.display()))?;
        }
    }
    Ok(())
}

/// Build an atomic native macOS `.app` bundle for the Contract app at `app_dir`.
pub fn build_app(app_dir: &Path, options: &MacosBuildOptions) -> Result<MacosProduct, String> {
    if !cfg!(target_os = "macos") {
        return Err("building a native macOS .app requires macOS with the Xcode macOS SDK".into());
    }
    let app_dir = app_dir
        .canonicalize()
        .map_err(|e| format!("resolve {}: {e}", app_dir.display()))?;
    let mut config = MacosAppConfig::load(&app_dir)?;
    if let Some(id) = &options.bundle_id_override {
        config.bundle_id = id.clone();
    }
    if let Some(v) = &options.version_override {
        config.version = v.clone();
    }
    if let Some(b) = &options.build_number_override {
        config.build_number = b.clone();
    }
    config.validate()?;

    let (plan, plan_bytes, origin_envelope) = compile_app_or_origin(&app_dir)?;
    let plan_digest = sha256_hex(origin_envelope.as_deref().unwrap_or(&plan_bytes));
    let mut selected = select_for_plan(&plan, &config, options.release);
    if origin_envelope.is_some() {
        selected.origin = true;
        selected.no_std = false;
        selected.styled_measure = true;
        selected.captured = None;
        selected.archive_plan.piece = "origin".to_owned();
        // `exact-apple-origin` supports the full capability-selected scene catalogue
        // (vectors, images, native hints, dialogs, typography, scene admission) on macOS,
        // while keeping `tier2` and `custom_fonts` off until wired into Origin.
        selected.archive_plan.tier2 = false;
        selected.tier2 = false;
        selected.custom_fonts = false;
    }

    let baked_vectors = if selected.vectors {
        Some(exact_vector::bake(&plan).map_err(|e| format!("bake vectors.bin: {e}"))?)
    } else {
        None
    };
    let font_stacks_json = if selected.custom_fonts && !selected.origin {
        exact_core_link::serialize_custom_font_stacks(&plan)
    } else {
        None
    };

    let out_dir = options
        .out_dir
        .clone()
        .unwrap_or_else(|| app_dir.join(".exact/build/macos"));
    if app_dir.join("app.ts").is_file() {
        return Err(
            "macOS native host does not yet link app.ts (ibex3); remove app.ts or target web/iOS"
                .into(),
        );
    }
    let work_dir = out_dir.join("work");
    fs::create_dir_all(&work_dir).map_err(|e| format!("create {}: {e}", work_dir.display()))?;

    let world_build = if !selected.origin {
        build_target_world_archive(&app_dir, macos_target_triple(), &work_dir)
            .map_err(|e| format!("build macOS Metal world archive: {e:?}"))?
    } else {
        None
    };
    let mut world_archive: Option<PathBuf> = None;
    if let Some((w_arc, _)) = world_build {
        selected.worlds = true;
        selected.archive_plan.worlds = true;
        selected.no_std = false;
        selected.styled_measure = true;
        world_archive = Some(w_arc);
    }

    // 1. Build the single Rust staticlib (`exact-apple-origin` for Origin apps, or Core-product).
    let (archive, origin_reg_h, origin_reg_swift) = if let Some(envelope) = &origin_envelope {
        let (arc, rh, rs) = build_target_origin_archive(
            &work_dir,
            macos_target_triple(),
            Some(&config.minimum_os),
            envelope,
            selected.clock,
            &selected.archive_plan.catalogue,
            selected.archive_plan.images,
            selected.archive_plan.literal_colours,
        )
        .map_err(|e| format!("build macOS Origin staticlib: {e:?}"))?;
        (arc, Some(rh), Some(rs))
    } else {
        let links_source = exact_core_link::emit_native_with_colours(
            &plan,
            selected.archive_plan.images,
            selected.archive_plan.tier2,
            selected.native_hints,
            selected.scene_admission,
            true,
        )
        .map_err(|e| format!("exact-core-link did not admit plan whole: {e}"))?;
        let arc = build_target_core_archive(&work_dir, &selected.archive_plan, &links_source)
            .map_err(|e| format!("build macOS Rust staticlib: {e:?}"))?;
        (arc, None, None)
    };

    // 2. Write matching Scene.h / Scene.swift, Links.h / Links.swift, and Bridge.h.
    let (scene_h, scene_swift) = scene_headers(
        selected.scene_admission,
        selected.archive_plan.catalogue.starts_with("rust-vectors"),
        selected.native_hints,
        selected.typography || selected.archive_plan.images,
        selected.archive_plan.images,
        selected.archive_plan.tier2,
    );
    fs::write(work_dir.join("Scene.h"), scene_h).map_err(|e| e.to_string())?;
    fs::write(work_dir.join("Scene.swift"), scene_swift).map_err(|e| e.to_string())?;
    if selected.tier2 {
        fs::write(work_dir.join("ExglWire.swift"), exact_scene::EXGL_SWIFT)
            .map_err(|e| e.to_string())?;
    }
    let ws = root();
    if selected.worlds {
        fs::copy(
            ws.join("apple/world/include/exact_world.h"),
            work_dir.join("exact_world.h"),
        )
        .map_err(|e| format!("copy exact_world.h: {e}"))?;
    }
    if selected.transport {
        fs::copy(
            ws.join("apple/transport/Carrier.h"),
            work_dir.join("Carrier.h"),
        )
        .map_err(|e| format!("copy Carrier.h: {e}"))?;
    }
    let (mut links_h, mut links_swift) = emit_links(&selected);
    if let Some(rh) = origin_reg_h {
        links_h.push_str(&rh);
    }
    if let Some(rs) = origin_reg_swift {
        links_swift.push_str("\n// Origin link registry\n");
        links_swift.push_str(&rs.replace("import AppKit\n", ""));
    }
    fs::write(work_dir.join("Links.h"), links_h).map_err(|e| e.to_string())?;
    fs::write(work_dir.join("Links.swift"), links_swift).map_err(|e| e.to_string())?;
    let mut bridge = String::from("#pragma once\n");
    if selected.native_hints {
        bridge.push_str("#define NATIVE_HINTS 1\n");
    }
    if selected.scene_admission {
        bridge.push_str("#define SCENE_ADMISSION 1\n");
    }
    if selected.archive_plan.images {
        bridge.push_str("#define IMAGES 1\n");
    }
    if selected.vectors {
        bridge.push_str("#define VECTORS 1\n");
    }
    bridge.push_str("#include \"Session.h\"\n#include \"Clock.h\"\n#include \"Links.h\"\n");
    fs::write(work_dir.join("Bridge.h"), bridge).map_err(|e| e.to_string())?;

    // 3. Compile Clock.c and link the Swift AppKit presenter against the single Rust archive.
    let sdk = sdk_tool("xcrun", &strings(&["--sdk", "macosx", "--show-sdk-path"]))
        .map_err(|e| format!("locate macOS SDK: {e:?}"))?;
    let swift_triple = swift_target_triple(&config.minimum_os);
    let clock_o = work_dir.join("Clock.o");
    let clang_status = Command::new("xcrun")
        .args([
            "--sdk",
            "macosx",
            "clang",
            "-target",
            &swift_triple,
            "-isysroot",
            &sdk,
            "-O2",
            "-I",
            ws.join("apple/include").to_str().unwrap(),
            "-c",
            ws.join("apple/swift/Clock.c").to_str().unwrap(),
            "-o",
            clock_o.to_str().unwrap(),
        ])
        .status()
        .map_err(|e| format!("invoke xcrun clang: {e}"))?;
    if !clang_status.success() {
        return Err(format!("compiling Clock.c failed with {clang_status}"));
    }

    let exec_name = config.executable_name();
    let stage_root = out_dir.join(format!(".stage-{exec_name}-{}", std::process::id()));
    if stage_root.exists() {
        let _ = fs::remove_dir_all(&stage_root);
    }
    let stage_bundle = stage_root.join(format!("{exec_name}.app"));
    let contents_dir = stage_bundle.join("Contents");
    let macos_dir = contents_dir.join("MacOS");
    let resources_dir = contents_dir.join("Resources");
    fs::create_dir_all(&macos_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&resources_dir).map_err(|e| e.to_string())?;

    let stage_exec = macos_dir.join(&exec_name);
    let swift_dir = ws.join("host/macos/swift");
    let mut swift_sources: Vec<PathBuf> = [
        "App.swift",
        "Snapshot.swift",
        "SessionView.swift",
        "Applier.swift",
        "Text.swift",
        "Controls.swift",
        "Input.swift",
    ]
    .iter()
    .map(|f| swift_dir.join(f))
    .collect();
    if selected.scroll {
        swift_sources.push(swift_dir.join("Scroll.swift"));
        swift_sources.push(swift_dir.join("RowRecycle.swift"));
    }
    if selected.router {
        swift_sources.push(swift_dir.join("Router.swift"));
    }
    if selected.dialogs {
        swift_sources.push(swift_dir.join("Dialogs.swift"));
    }
    if selected.dialogs || selected.menus {
        swift_sources.push(swift_dir.join("Menus.swift"));
    }
    if selected.nav_chrome || selected.material || selected.router {
        swift_sources.push(swift_dir.join("Chrome.swift"));
    }
    if selected.field {
        swift_sources.push(swift_dir.join("DragDrop.swift"));
    }
    if selected.origin {
        swift_sources.push(swift_dir.join("OriginStartup.swift"));
    }
    if selected.video {
        swift_sources.push(swift_dir.join("VideoView.swift"));
    }
    if selected.worlds {
        swift_sources.push(ws.join("apple/world/swift/WorldAudio.swift"));
        swift_sources.push(swift_dir.join("WorldView.swift"));
    }
    if selected.field {
        swift_sources.push(swift_dir.join("Field.swift"));
    }
    if selected.tier2 {
        swift_sources.push(swift_dir.join("GlyphText.swift"));
        swift_sources.push(work_dir.join("ExglWire.swift"));
    }
    if selected.archive_plan.images {
        swift_sources.push(swift_dir.join("Images.swift"));
    }
    if selected.vectors {
        swift_sources.push(ws.join("apple/vectors/swift/VectorRecord.swift"));
        swift_sources.push(swift_dir.join("Vectors.swift"));
    }
    if selected.transport {
        swift_sources.push(ws.join("apple/transport/Carrier.swift"));
        swift_sources.push(swift_dir.join("TransportHost.swift"));
    }
    if selected.clock {
        swift_sources.push(swift_dir.join("Wake.swift"));
    }
    if selected.custom_fonts {
        swift_sources.push(swift_dir.join("Fonts.swift"));
    }
    if selected.archive_plan.development {
        swift_sources.push(swift_dir.join("ControlServer.swift"));
    }
    swift_sources.push(work_dir.join("Scene.swift"));
    swift_sources.push(work_dir.join("Links.swift"));

    let mut swift_args = strings(&[
        "--sdk",
        "macosx",
        "swiftc",
        "-parse-as-library",
        "-swift-version",
        "5",
        "-target",
        &swift_triple,
        "-sdk",
        &sdk,
        "-import-objc-header",
        work_dir.join("Bridge.h").to_str().unwrap(),
        "-I",
        work_dir.to_str().unwrap(),
        "-I",
        ws.join("apple/include").to_str().unwrap(),
        "-framework",
        "AppKit",
        "-framework",
        "CoreText",
        "-framework",
        "QuartzCore",
        "-framework",
        "Security",
        "-Xlinker",
        "-dead_strip",
    ]);
    if selected.archive_plan.images {
        swift_args.extend(strings(&["-framework", "ImageIO"]));
    }
    if selected.video || selected.worlds {
        swift_args.extend(strings(&["-framework", "AVFoundation"]));
    }
    if selected.worlds {
        swift_args.extend(strings(&[
            "-framework",
            "Metal",
            "-framework",
            "MetalPerformanceShaders",
            "-framework",
            "GameController",
            "-Xlinker",
            "-u",
            "-Xlinker",
            "_exact_snapshot_admits_canvas",
        ]));
    }
    if options.release {
        swift_args.extend(strings(&["-Osize", "-whole-module-optimization"]));
    } else {
        swift_args.extend(strings(&["-Onone", "-D", "DEVELOPMENT"]));
    }
    if selected.origin {
        swift_args.extend(strings(&[
            "-Xlinker",
            "-u",
            "-Xlinker",
            "_exact_apple_origin_start",
        ]));
    }
    if selected.captured.is_some_and(|c| c.shown) {
        swift_args.extend(strings(&["-D", "CAPTURED_SHOWN"]));
    }
    for src in &swift_sources {
        swift_args.push(src.display().to_string());
    }
    swift_args.push(clock_o.display().to_string());
    swift_args.push(archive.display().to_string());
    if let Some(w_arc) = &world_archive {
        swift_args.push(w_arc.display().to_string());
    }
    swift_args.extend(strings(&["-o", stage_exec.to_str().unwrap()]));
    run_swift(&swift_args, &work_dir)
        .map_err(|e| format!("compile/link macOS Swift host: {e:?}"))?;

    if options.release {
        let _ = Command::new("/usr/bin/strip")
            .args(["-x", stage_exec.to_str().unwrap()])
            .status();
    }

    // 4. Write Resources (`plan.bin` or `origin.plan`, `vectors.bin`, `font-stacks.json`, `assets/`).
    if let Some(envelope) = origin_envelope {
        fs::write(resources_dir.join("origin.plan"), envelope).map_err(|e| e.to_string())?;
    } else {
        fs::write(resources_dir.join("plan.bin"), &plan_bytes).map_err(|e| e.to_string())?;
    }
    if let Some(vec_bytes) = baked_vectors {
        fs::write(resources_dir.join("vectors.bin"), vec_bytes).map_err(|e| e.to_string())?;
    }
    if let Some(font_json) = font_stacks_json {
        fs::write(resources_dir.join("font-stacks.json"), font_json).map_err(|e| e.to_string())?;
    }
    let assets_src = app_dir.join("assets");
    if assets_src.is_dir() {
        copy_dir_recursive(&assets_src, &resources_dir.join("assets"))?;
    }
    let has_bundled_fonts = selected.custom_fonts && resources_dir.join("assets/fonts").is_dir();
    let plist_xml = render_info_plist_with_fonts(&config, has_bundled_fonts)?;
    fs::write(contents_dir.join("Info.plist"), plist_xml).map_err(|e| e.to_string())?;

    let signed = if !options.unsigned {
        let sign = Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(&stage_bundle)
            .output()
            .map_err(|e| format!("invoke codesign: {e}"))?;
        if !sign.status.success() {
            return Err(format!(
                "codesign failed ({}): {}",
                sign.status,
                String::from_utf8_lossy(&sign.stderr)
            ));
        }
        true
    } else {
        false
    };

    // 5. Atomic swap into final `<out_dir>/<ExecName>.app`.
    let final_bundle = out_dir.join(format!("{exec_name}.app"));
    if final_bundle.exists() {
        fs::remove_dir_all(&final_bundle)
            .map_err(|e| format!("replace {}: {e}", final_bundle.display()))?;
    }
    fs::rename(&stage_bundle, &final_bundle)
        .map_err(|e| format!("install {}: {e}", final_bundle.display()))?;
    let _ = fs::remove_dir_all(&stage_root);

    let final_exec = final_bundle.join("Contents/MacOS").join(&exec_name);
    let executable_bytes = fs::metadata(&final_exec).map_err(|e| e.to_string())?.len();
    let bundle_bytes = directory_bytes(&final_bundle).map_err(|e| e.to_string())?;
    Ok(MacosProduct {
        bundle: final_bundle,
        executable: final_exec,
        identifier: config.bundle_id,
        catalogue: selected.archive_plan.catalogue,
        piece: selected.archive_plan.piece,
        no_std: selected.no_std,
        signed,
        executable_bytes,
        bundle_bytes,
        plan_digest,
    })
}

/// Build or reuse a cached stampable dynamic-core macOS dev host (`LLP 1252` D1.3),
/// then stamp `plan.bin`, `vectors.bin`, `font-stacks.json`, and `assets/` into
/// `<cache_dir>/ExactDevHost.app` in ~50–150 ms.
pub fn build_or_stamp_dev_host(app_dir: &Path, cache_dir: &Path) -> Result<MacosProduct, String> {
    if !cfg!(target_os = "macos") {
        return Err(
            "building a native macOS dev host requires macOS with the Xcode macOS SDK".into(),
        );
    }
    let app_dir = app_dir
        .canonicalize()
        .map_err(|e| format!("resolve {}: {e}", app_dir.display()))?;
    let config = MacosAppConfig::load(&app_dir)?;
    let (plan, plan_bytes) = compile_app_plan(&app_dir)?;
    let plan_digest = sha256_hex(&plan_bytes);
    let needs_tier2 = selection::needs_tier2_text(&plan);
    let host_bundle = cache_dir.join("ExactDevHost.app");
    let host_exec = host_bundle.join("Contents/MacOS/ExactDevHost");

    // If the app promotes to Tier-2 inline text (which requires `--features tier2-text` not
    // compiled into the shared dynamic archive), fall back to a full per-app dev build so
    // `exact dev macos` never drops Tier-2 glyphs (`LLP 1252` D1.3).
    if needs_tier2 {
        return build_app(
            &app_dir,
            &MacosBuildOptions {
                release: false,
                unsigned: false,
                out_dir: Some(cache_dir.to_path_buf()),
                bundle_id_override: None,
                version_override: None,
                build_number_override: None,
            },
        );
    }

    // Compile the cached dynamic-core host once per cache directory.
    if !host_exec.is_file() {
        let work_dir = cache_dir.join("work");
        fs::create_dir_all(&work_dir).map_err(|e| e.to_string())?;
        let ws = root();
        let archive = build_target_dynamic_core_archive(
            &work_dir,
            macos_target_triple(),
            Some(&config.minimum_os),
        )
        .map_err(|e| format!("build dynamic macOS core archive: {e:?}"))?;
        let dynamic_selected = SelectedPlan {
            archive_plan: CoreArchivePlan {
                target: macos_target_triple().to_owned(),
                deployment_target: Some(config.minimum_os.clone()),
                development: true,
                catalogue: "rust-vectors-admission-images".to_owned(),
                piece: "inputs".to_owned(),
                images: true,
                worlds: false,
                tier2: false,
                gestures: false,
                tier2_stress_lab: false,
                literal_colours: true,
            },
            typography: true,
            custom_fonts: true,
            native_hints: true,
            scene_admission: true,
            appearance: true,
            visual_effects: true,
            snap: true,
            scroll: true,
            field: true,
            textarea: true,
            vectors: true,
            transport: true,
            clock: true,
            heading: true,
            test_identifiers: true,
            router: true,
            menus: true,
            dialogs: true,
            dialog_commands: false,
            nav_chrome: true,
            hrefs: true,
            material: true,
            box_shadow: true,
            hover: true,
            field_keys: true,
            video: true,
            worlds: false,
            origin: false,
            captured: Some(CapturedInputs {
                clock: true,
                shown: true,
            }),
            styled_measure: true,
            no_std: false,
            tier2: false,
        };
        let (scene_h, scene_swift) = scene_headers(true, true, true, true, true, false);
        fs::write(work_dir.join("Scene.h"), scene_h).map_err(|e| e.to_string())?;
        fs::write(work_dir.join("Scene.swift"), scene_swift).map_err(|e| e.to_string())?;
        fs::copy(
            ws.join("apple/transport/Carrier.h"),
            work_dir.join("Carrier.h"),
        )
        .map_err(|e| e.to_string())?;
        let (links_h, links_swift) = emit_links(&dynamic_selected);
        fs::write(work_dir.join("Links.h"), links_h).map_err(|e| e.to_string())?;
        fs::write(work_dir.join("Links.swift"), links_swift).map_err(|e| e.to_string())?;
        fs::write(
            work_dir.join("Bridge.h"),
            "#pragma once\n#define NATIVE_HINTS 1\n#define SCENE_ADMISSION 1\n#define IMAGES 1\n#define VECTORS 1\n#include \"Session.h\"\n#include \"Clock.h\"\n#include \"Links.h\"\n",
        )
        .map_err(|e| e.to_string())?;
        let sdk = sdk_tool("xcrun", &strings(&["--sdk", "macosx", "--show-sdk-path"]))
            .map_err(|e| format!("locate macOS SDK: {e:?}"))?;
        let swift_triple = swift_target_triple(&config.minimum_os);
        let clock_o = work_dir.join("Clock.o");
        let st = Command::new("xcrun")
            .args([
                "--sdk",
                "macosx",
                "clang",
                "-target",
                &swift_triple,
                "-isysroot",
                &sdk,
                "-O2",
                "-I",
                ws.join("apple/include").to_str().unwrap(),
                "-c",
                ws.join("apple/swift/Clock.c").to_str().unwrap(),
                "-o",
                clock_o.to_str().unwrap(),
            ])
            .status()
            .map_err(|e| e.to_string())?;
        if !st.success() {
            return Err("compile Clock.c for macOS dev host failed".into());
        }
        let stage = cache_dir.join(format!(".stage-dev-{}", std::process::id()));
        let _ = fs::remove_dir_all(&stage);
        let stage_app = stage.join("ExactDevHost.app");
        let stage_macos = stage_app.join("Contents/MacOS");
        let stage_res = stage_app.join("Contents/Resources");
        fs::create_dir_all(&stage_macos).map_err(|e| e.to_string())?;
        fs::create_dir_all(&stage_res).map_err(|e| e.to_string())?;
        let stage_exec = stage_macos.join("ExactDevHost");
        let swift_dir = ws.join("host/macos/swift");
        let mut sources: Vec<PathBuf> = [
            "App.swift",
            "Snapshot.swift",
            "SessionView.swift",
            "Applier.swift",
            "Text.swift",
            "Controls.swift",
            "Scroll.swift",
            "RowRecycle.swift",
            "Router.swift",
            "Menus.swift",
            "Dialogs.swift",
            "Chrome.swift",
            "DragDrop.swift",
            "Field.swift",
            "Images.swift",
            "Vectors.swift",
            "TransportHost.swift",
            "Wake.swift",
            "Fonts.swift",
            "VideoView.swift",
            "ControlServer.swift",
            "Input.swift",
        ]
        .iter()
        .map(|f| swift_dir.join(f))
        .collect();
        sources.push(ws.join("apple/vectors/swift/VectorRecord.swift"));
        sources.push(ws.join("apple/transport/Carrier.swift"));
        sources.push(work_dir.join("Scene.swift"));
        sources.push(work_dir.join("Links.swift"));

        let mut args = strings(&[
            "--sdk",
            "macosx",
            "swiftc",
            "-parse-as-library",
            "-swift-version",
            "5",
            "-Onone",
            "-D",
            "DEVELOPMENT",
            "-D",
            "CAPTURED_SHOWN",
            "-target",
            &swift_triple,
            "-sdk",
            &sdk,
            "-import-objc-header",
            work_dir.join("Bridge.h").to_str().unwrap(),
            "-I",
            work_dir.to_str().unwrap(),
            "-I",
            ws.join("apple/include").to_str().unwrap(),
            "-framework",
            "AppKit",
            "-framework",
            "CoreText",
            "-framework",
            "QuartzCore",
            "-framework",
            "Security",
            "-framework",
            "ImageIO",
            "-framework",
            "AVFoundation",
        ]);
        for s in &sources {
            args.push(s.display().to_string());
        }
        args.push(clock_o.display().to_string());
        args.push(archive.display().to_string());
        args.extend(strings(&["-o", stage_exec.to_str().unwrap()]));
        run_swift(&args, &work_dir).map_err(|e| format!("compile macOS dev host: {e:?}"))?;

        let mut dev_cfg = config.clone();
        dev_cfg.name = "ExactDevHost".to_owned();
        let plist = render_info_plist_with_fonts(&dev_cfg, false)?;
        fs::write(stage_app.join("Contents/Info.plist"), plist).map_err(|e| e.to_string())?;
        if host_bundle.exists() {
            let _ = fs::remove_dir_all(&host_bundle);
        }
        fs::rename(&stage_app, &host_bundle).map_err(|e| e.to_string())?;
        let _ = fs::remove_dir_all(&stage);
    }

    // Fast stamp: overwrite `Contents/Resources/` (`plan.bin`, `vectors.bin`, `font-stacks.json`,
    // clean `assets/`) and refresh `Contents/Info.plist` for the stamped app's metadata & fonts.
    let res_dir = host_bundle.join("Contents/Resources");
    fs::create_dir_all(&res_dir).map_err(|e| e.to_string())?;
    fs::write(res_dir.join("plan.bin"), &plan_bytes).map_err(|e| e.to_string())?;
    if selection::native(&plan, "Svg") {
        let vec_bytes = exact_vector::bake(&plan).map_err(|e| format!("bake vectors.bin: {e}"))?;
        fs::write(res_dir.join("vectors.bin"), vec_bytes).map_err(|e| e.to_string())?;
    } else {
        let _ = fs::remove_file(res_dir.join("vectors.bin"));
    }
    if let Some(font_json) = exact_core_link::serialize_custom_font_stacks(&plan) {
        fs::write(res_dir.join("font-stacks.json"), font_json).map_err(|e| e.to_string())?;
    } else {
        let _ = fs::remove_file(res_dir.join("font-stacks.json"));
    }
    let assets_dst = res_dir.join("assets");
    if assets_dst.exists() {
        let _ = fs::remove_dir_all(&assets_dst);
    }
    let assets_src = app_dir.join("assets");
    if assets_src.is_dir() {
        copy_dir_recursive(&assets_src, &assets_dst)?;
    }
    let mut stamped_cfg = config.clone();
    stamped_cfg.name = "ExactDevHost".to_owned();
    let has_bundled_fonts =
        exact_core_link::plan_uses_custom_fonts(&plan) && assets_dst.join("fonts").is_dir();
    let stamped_plist = render_info_plist_with_fonts(&stamped_cfg, has_bundled_fonts)?;
    fs::write(host_bundle.join("Contents/Info.plist"), stamped_plist).map_err(|e| e.to_string())?;
    let _ = Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-"])
        .arg(&host_bundle)
        .output();

    let executable_bytes = fs::metadata(&host_exec).map_err(|e| e.to_string())?.len();
    let bundle_bytes = directory_bytes(&host_bundle).map_err(|e| e.to_string())?;
    Ok(MacosProduct {
        bundle: host_bundle,
        executable: host_exec,
        identifier: config.bundle_id,
        catalogue: "rust-vectors-admission-images".to_owned(),
        piece: "inputs".to_owned(),
        no_std: false,
        signed: true,
        executable_bytes,
        bundle_bytes,
        plan_digest,
    })
}

/// Expose the underlying Cargo command line for unit tests verifying single-archive selection.
pub fn preview_recipe_args(
    plan: &Plan,
    config: &MacosAppConfig,
    release: bool,
) -> Result<(SelectedPlan, Vec<String>), String> {
    let selected = select_for_plan(plan, config, release);
    let args = core_archive_recipe("out", &selected.archive_plan, Some("links.rs"))
        .map_err(|e| format!("{e:?}"))?;
    Ok((selected, args))
}
