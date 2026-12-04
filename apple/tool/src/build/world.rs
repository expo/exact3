use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::process::Command;

pub(super) fn header() -> &'static str {
    include_str!("../../../world/include/exact_world.h")
}

pub(super) fn swift_source(root: &Path) -> PathBuf {
    root.join("apple/world/swift/WorldView.swift")
}

pub(super) fn write_manifest(bundle: &Path, worlds: &BTreeMap<String, String>) -> Result<()> {
    if worlds.is_empty() {
        return Ok(());
    }
    let names: Vec<&String> = worlds.keys().collect();
    let json = serde_json::to_string(&names).map_err(|e| e.to_string())?;
    fs::write(bundle.join("worlds.json"), json).map_err(|e| e.to_string())?;
    Ok(())
}

fn crate_rel_path(crate_name: &str) -> Result<&'static str> {
    match crate_name {
        "exact-game-plant-life" => Ok("game/fixtures/plant-life"),
        "exact-game-spectacle" => Ok("game/fixtures/spectacle"),
        "exact-game-drift" => Ok("game/fixtures/drift"),
        "exact-game-wharf" => Ok("game/fixtures/wharf"),
        other => Err(format!("unsupported Apple world crate: {other}").into()),
    }
}

fn spec_call(crate_name: &str, baked_shaders: &BTreeSet<&str>) -> Result<&'static str> {
    match crate_name {
        "exact-game-plant-life" => Ok("plant_life_spec()"),
        "exact-game-spectacle" => {
            if baked_shaders.contains("exact-game-spectacle") {
                Ok("spectacle_spec()")
            } else {
                Ok("exact_game_spectacle::hosted_spec()")
            }
        }
        "exact-game-drift" => Ok("drift_spec()"),
        "exact-game-wharf" => Ok("wharf_spec()"),
        other => Err(format!("unsupported Apple world crate: {other}").into()),
    }
}

fn metal_shader_target(target: &str) -> Result<&'static str> {
    match target {
        "aarch64-apple-ios" => Ok("ios"),
        "aarch64-apple-ios-sim" | "x86_64-apple-ios" => Ok("ios-sim"),
        other => Err(format!("unsupported Apple Metal shader target: {other}").into()),
    }
}

fn bake_world_shaders(
    root: &Path,
    target: &str,
    out_dir: &Path,
    wrapper_dir: &Path,
    crates: &BTreeSet<&str>,
) -> Result<BTreeSet<&'static str>> {
    let mut baked = BTreeSet::new();
    if crates.contains("exact-game-spectacle") {
        let metal_target = metal_shader_target(target)?;
        let bundle = wrapper_dir.join("spectacle.shaders");
        let game_manifest = root.join("game/Cargo.toml");
        let game_target = root.join("game/target");
        let bake_target = if game_target.is_dir() {
            game_target
        } else {
            out_dir.join("world-bake-target")
        };
        let output = Command::new("cargo")
            .args([
                "run",
                "--offline",
                "--manifest-path",
                &game_manifest.display().to_string(),
                "-p",
                "exact-game-spectacle",
                "--example",
                "bake_shaders",
                "--",
                metal_target,
                &bundle.display().to_string(),
            ])
            .env("CARGO_TARGET_DIR", &bake_target)
            .output()
            .map_err(|e| format!("failed to spawn spectacle shader baker: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "spectacle Metal shader baking failed for {metal_target}: {stderr}"
            )
            .into());
        }
        if !bundle.is_file() {
            return Err(format!("missing baked shader bundle at {}", bundle.display()).into());
        }
        baked.insert("exact-game-spectacle");
    }
    Ok(baked)
}

fn generate_wrapper_manifest(root: &Path, crates: &BTreeSet<&str>) -> Result<String> {
    let mut out = String::new();
    let root_esc = root.display().to_string().replace('\\', "\\\\");
    let _ = writeln!(out, "[workspace]\n");
    let _ = writeln!(out, "[package]");
    let _ = writeln!(out, "name = \"exact-apple-world-app\"");
    let _ = writeln!(out, "version = \"0.1.0\"");
    let _ = writeln!(out, "edition = \"2021\"");
    let _ = writeln!(out, "publish = false\n");
    let _ = writeln!(out, "[lib]");
    let _ = writeln!(out, "crate-type = [\"staticlib\"]\n");
    let _ = writeln!(out, "[dependencies]");
    let _ = writeln!(
        out,
        "exact-apple-world = {{ path = \"{root_esc}/apple/world\" }}"
    );
    let _ = writeln!(
        out,
        "exact-game-hosted = {{ path = \"{root_esc}/game/hosted\" }}"
    );
    let needs_helpers = crates.iter().any(|c| {
        matches!(
            *c,
            "exact-game-plant-life" | "exact-game-drift" | "exact-game-wharf"
        )
    });
    if needs_helpers {
        let _ = writeln!(
            out,
            "exact-game-core = {{ path = \"{root_esc}/game/core\" }}"
        );
        let _ = writeln!(
            out,
            "exact-game-render-core = {{ path = \"{root_esc}/game/render-core\" }}"
        );
        let _ = writeln!(
            out,
            "exact-game-session = {{ path = \"{root_esc}/game/session\" }}"
        );
    }
    for crate_name in crates {
        let rel = crate_rel_path(crate_name)?;
        let _ = writeln!(out, "{crate_name} = {{ path = \"{root_esc}/{rel}\" }}");
    }
    Ok(out)
}

fn generate_wrapper_source(
    worlds: &BTreeMap<String, String>,
    crates: &BTreeSet<&str>,
    baked_shaders: &BTreeSet<&str>,
) -> Result<String> {
    let mut out = String::new();
    out.push_str("use std::ffi::c_void;\n");
    out.push_str(
        "pub use exact_apple_world::ffi::{\n    exact_world_close, exact_world_focus, exact_world_key, exact_world_pointer,\n    exact_world_post_message, exact_world_pressure, exact_world_resize,\n    exact_world_set_suspended, exact_world_set_visible, exact_world_take_record,\n    ExactWorldHandle,\n};\n\n",
    );
    out.push_str("type WakeFn = Option<extern \"C\" fn(usize)>;\n\n");

    if crates.contains("exact-game-plant-life") {
        out.push_str(
            r#"fn plant_life_producers(r: &mut exact_game_render_core::Renderer) {
    exact_game_plant_life::host::producers(r);
}

fn plant_life_spec() -> exact_game_hosted::HostSpec {
    let mut last_note = String::new();
    let mut spec = exact_game_hosted::HostSpec::standalone(
        |_| {
            Ok(exact_game_session::Origin::of::<
                exact_game_plant_life::contract_hud::ContractWindowed,
            >(
                exact_game_plant_life::IDENTITY,
                exact_game_core::data::encode(&exact_game_plant_life::Args::default()),
                exact_game_plant_life::SEED,
                plant_life_producers,
            ))
        },
        exact_game_plant_life::drawn::bindings(),
    );
    spec.post_topic = Some(exact_game_plant_life::contract_hud::SAY);
    spec.record = Some(Box::new(
        move |sim: &exact_game_core::Sim, unread: exact_game_session::Unread<'_>| {
            for entry in unread.entries {
                let cue = match entry {
                    exact_game_session::Entry::Out {
                        out:
                            exact_game_core::Outbound::Cue(c)
                            | exact_game_core::Outbound::Replayed(c),
                        ..
                    } => c,
                    _ => continue,
                };
                if cue.key.kind == exact_game_plant_life::NOTE.id {
                    if let Ok(note) = cue.value::<exact_game_plant_life::Note>() {
                        last_note = exact_game_plant_life::contract_hud::describe_note(&note);
                    }
                }
            }
            let json = exact_game_plant_life::contract_hud::hud_json_from_sim(sim, &last_note);
            Ok((json, Vec::new()))
        },
    ));
    spec
}

"#,
        );
    }

    if crates.contains("exact-game-drift") {
        out.push_str(
            r#"struct DrawnDrift;

impl exact_game_core::Game for DrawnDrift {
    type Args = exact_game_drift::Args;

    fn registration() -> exact_game_core::Registration {
        exact_game_drift::Drift::registration()
    }

    fn setup(w: &mut exact_game_core::World, args: &exact_game_drift::Args) {
        exact_game_drift::Drift::setup(w, args);
        let mut bodies = Vec::new();
        w.query::<&exact_game_drift::Body>()
            .for_each_entity(|e, b| bodies.push((e, b.position)));
        for (entity, position) in bodies {
            w.insert(
                entity,
                exact_game_core::Transform(exact_game_core::math::Pose {
                    translation: exact_game_core::math::Vec3::new(position.x, position.y, 0.0),
                    ..exact_game_core::math::Pose::IDENTITY
                }),
            );
        }
        let (places, behind) = exact_game_drift::PROPS;
        for [x, y] in places {
            w.spawn(exact_game_core::Transform(exact_game_core::math::Pose {
                translation: exact_game_core::math::Vec3::new(x, y, behind),
                ..exact_game_core::math::Pose::IDENTITY
            }));
        }
    }

    fn tick(
        w: &mut exact_game_core::World,
        input: &exact_game_core::Input,
        args: &exact_game_drift::Args,
    ) {
        exact_game_drift::Drift::tick(w, input, args);
    }

    fn present(
        w: &exact_game_core::Read,
        p: &mut exact_game_core::Present,
        settings: &exact_game_core::Settings,
    ) {
        exact_game_drift::Drift::present(w, p, settings);
    }

    fn view(w: &exact_game_core::Read, v: &mut exact_game_core::ViewTick) {
        exact_game_drift::Drift::view(w, v);
    }
}

fn drift_producers(r: &mut exact_game_render_core::Renderer) {
    r.add(exact_game_drift::sprites());
    r.add(exact_game_drift::meshes());
}

fn drift_spec() -> exact_game_hosted::HostSpec {
    exact_game_hosted::HostSpec::standalone(
        |_| {
            Ok(exact_game_session::Origin::of::<DrawnDrift>(
                exact_game_core::Identity::default(),
                exact_game_core::data::encode(&exact_game_drift::Args::default()),
                exact_game_drift::SEED,
                drift_producers,
            ))
        },
        exact_game_drift::bindings(),
    )
}

"#,
        );
    }

    if crates.contains("exact-game-wharf") {
        out.push_str(
            r#"fn wharf_producers(r: &mut exact_game_render_core::Renderer) {
    exact_game_wharf::producers(r);
}

fn wharf_bindings() -> exact_game_hosted::Bindings {
    let mut b = exact_game_hosted::Bindings::new();
    let _ = b.bind_action(exact_game_core::Player(0), "drop", "Space");
    let _ = b.bind_action(exact_game_core::Player(0), "left", "ArrowLeft");
    let _ = b.bind_action(exact_game_core::Player(0), "right", "ArrowRight");
    b
}

fn wharf_spec() -> exact_game_hosted::HostSpec {
    exact_game_hosted::HostSpec::standalone(
        |_| {
            Ok(exact_game_session::Origin::of::<exact_game_wharf::WharfGame>(
                exact_game_wharf::IDENTITY,
                exact_game_core::data::encode(&exact_game_wharf::Args::default()),
                1,
                wharf_producers,
            ))
        },
        wharf_bindings(),
    )
}

"#,
        );
    }

    if baked_shaders.contains("exact-game-spectacle") {
        out.push_str(
            r#"const SPECTACLE_SHADERS: &[u8] = include_bytes!("../spectacle.shaders");

fn spectacle_spec() -> exact_game_hosted::HostSpec {
    exact_game_spectacle::hosted_spec()
        .with_shader_bundle(SPECTACLE_SHADERS)
        .expect("baked spectacle Metal shaders")
}

"#,
        );
    }

    out.push_str("fn spec_for_surface(surface: &str) -> Option<exact_game_hosted::HostSpec> {\n");
    out.push_str("    match surface {\n");
    for (surface, crate_name) in worlds {
        let call = spec_call(crate_name, baked_shaders)?;
        let _ = writeln!(out, "        {surface:?} => Some({call}),");
    }
    out.push_str("        _ => None,\n");
    out.push_str("    }\n}\n\n");

    out.push_str(
        r#"#[no_mangle]
pub unsafe extern "C" fn exact_world_mount(
    surface_name: *const u8,
    surface_name_len: usize,
    metal_layer: *mut c_void,
    width_px: u32,
    height_px: u32,
    scale: f32,
    wake_context: usize,
    wake_signal: WakeFn,
    wake_release: WakeFn,
) -> *mut ExactWorldHandle {
    exact_apple_world::ffi::mount_world_with_factory(
        spec_for_surface,
        surface_name,
        surface_name_len,
        metal_layer,
        width_px,
        height_px,
        scale,
        wake_context,
        wake_signal,
        wake_release,
    )
}
"#,
    );
    Ok(out)
}

/// Builds a per-app `libexact_apple_world_app.a` linking `exact-apple-world`
/// together with ONLY the world crate(s) declared in `app.json` `"worlds"` (P9).
pub(super) fn build_archive(
    root: &Path,
    target: &str,
    out_dir: &Path,
    worlds: &BTreeMap<String, String>,
) -> Result<PathBuf> {
    let crates: BTreeSet<&str> = worlds.values().map(String::as_str).collect();
    let wrapper_dir = out_dir.join("world-wrapper");
    let src_dir = wrapper_dir.join("src");
    fs::create_dir_all(&src_dir).map_err(|e| e.to_string())?;
    let baked_shaders = bake_world_shaders(root, target, out_dir, &wrapper_dir, &crates)?;
    let manifest_text = generate_wrapper_manifest(root, &crates)?;
    let source_text = generate_wrapper_source(worlds, &crates, &baked_shaders)?;
    let manifest = wrapper_dir.join("Cargo.toml");
    fs::write(&manifest, manifest_text).map_err(|e| e.to_string())?;
    fs::write(src_dir.join("lib.rs"), source_text).map_err(|e| e.to_string())?;
    let lock_src = root.join("apple/world/Cargo.lock");
    let lock_dst = wrapper_dir.join("Cargo.lock");
    if lock_src.is_file() && !lock_dst.exists() {
        fs::copy(&lock_src, &lock_dst).map_err(|e| e.to_string())?;
    }

    let cargo_target = out_dir.join("world-target");
    let output = Command::new("cargo")
        .args([
            "build",
            "--offline",
            "--manifest-path",
            &manifest.display().to_string(),
            "--release",
            "--target",
            target,
            "--message-format=json",
        ])
        .env("CARGO_TARGET_DIR", &cargo_target)
        .output()
        .map_err(|e| format!("failed to spawn cargo for exact-apple-world-app: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(
            format!("exact-apple-world-app build failed for target {target}: {stderr}").into(),
        );
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let archive = core_product::artifact_archive(&stdout, "exact_apple_world_app")
        .ok_or_else(|| format!("Cargo reported no world archive for target {target}"))?;
    if !archive.is_file() {
        return Err(format!("missing compiled world archive at {}", archive.display()).into());
    }
    Ok(archive)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapper_links_only_declared_world_crates() {
        let root = Path::new("/repo");
        let mut plant = BTreeMap::new();
        plant.insert("world".into(), "exact-game-plant-life".into());
        let plant_crates: BTreeSet<&str> = plant.values().map(String::as_str).collect();
        let empty_baked = BTreeSet::new();
        let manifest = generate_wrapper_manifest(root, &plant_crates).expect("plant manifest");
        let source =
            generate_wrapper_source(&plant, &plant_crates, &empty_baked).expect("plant source");
        assert!(manifest.contains("exact-game-plant-life"));
        assert!(!manifest.contains("exact-game-spectacle"));
        assert!(!manifest.contains("exact-game-drift"));
        assert!(!manifest.contains("exact-game-wharf"));
        assert!(source.contains("plant_life_spec()"));
        assert!(!source.contains("exact_game_spectacle"));
        assert!(!source.contains("SPECTACLE_SHADERS"));

        let mut spec = BTreeMap::new();
        spec.insert("world".into(), "exact-game-spectacle".into());
        let spec_crates: BTreeSet<&str> = spec.values().map(String::as_str).collect();
        let manifest = generate_wrapper_manifest(root, &spec_crates).expect("spectacle manifest");
        let source =
            generate_wrapper_source(&spec, &spec_crates, &empty_baked).expect("spectacle source");
        assert!(manifest.contains("exact-game-spectacle"));
        assert!(!manifest.contains("exact-game-plant-life"));
        assert!(!manifest.contains("exact-game-drift"));
        assert!(source.contains("exact_game_spectacle::hosted_spec()"));

        let baked = BTreeSet::from(["exact-game-spectacle"]);
        let baked_source =
            generate_wrapper_source(&spec, &spec_crates, &baked).expect("baked spectacle source");
        assert!(baked_source.contains("const SPECTACLE_SHADERS"));
        assert!(baked_source.contains("with_shader_bundle(SPECTACLE_SHADERS)"));
        assert!(baked_source.contains("Some(spectacle_spec())"));
    }
}
