//! Stamp one cached host from a private copy of the app.
use super::*;
use publication::Output;
pub use publication::Publication;
pub struct Resident;
impl Resident {
    pub fn app_sources(bytes: &[u8]) -> Result<Vec<String>> {
        crate::selection::app_sources(bytes)
    }
    pub fn check(session: &str, app: &Path) -> Result<()> {
        let valid = session
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if session.is_empty() || session.len() > 40 || !valid {
            return Err("session id needs 1..40 ASCII letters, digits or hyphens".into());
        }
        fs::metadata(app.join("app.contract")).map_err(|e| e.to_string())?;
        reject_swift(app, app)
    }
    pub fn preflight(session: &str, app: &Path) -> Result<Option<PathBuf>> {
        Self::check(session, app)?;
        let manifest = contract::Manifest::read(app)?;
        let id = manifest.id;
        if !id.split('.').all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }) {
            return Err("open ios: invalid app.id; repair ASCII labels in app.json".into());
        }
        let (plan, map) = origin::compile(
            &app.join("app.contract"),
            origin::Target::Resident,
            |errors| contract::format_compile_errors(&errors).into(),
        )?;
        haptics::Patterns::for_plan(app, &manifest.json, &plan)?;
        let mut admission = Admission::default();
        let canvas = crate::selection::resident_canvas(&plan, app, None)?;
        inspect(&plan, &map, app, canvas, &mut admission);
        let names = Self::app_sources(&plan.encode())?;
        let worker = if names.is_empty() {
            None
        } else {
            crate::raise_open_file_limit();
            match exact_engine_carrier::built(app) {
                Ok(worker) => Some(worker),
                Err(error) => {
                    let message = format!(
                        "open ios {id}: app sources {} need a data carrier. {error}",
                        names.join(", ")
                    );
                    admission.push(message.clone().into(), message);
                    None
                }
            }
        };
        admission.finish()?;
        Ok(worker)
    }
    pub fn launch(session: &str, out: &Path, app: &Path) -> Result<Publication> {
        Self::launch_with(session, out, app, |_| Ok(()))
    }
    pub fn launch_with(
        session: &str,
        out: &Path,
        app: &Path,
        stage: impl FnMut(&str) -> Result<()>,
    ) -> Result<Publication> {
        Self::check(session, app)?;
        let output = Output::claim(out)?;
        let source = out.join("source/app.contract");
        if source.parent().unwrap().exists() {
            fs::remove_dir_all(source.parent().unwrap()).map_err(|e| e.to_string())?;
        }
        copy(app, source.parent().unwrap())?;
        prebuilt::stamp_with(session, || Ok(output), &source, app, stage, None, None)
    }
}
pub(super) fn copy(from: &Path, to: &Path) -> Result<()> {
    copy_dir(from, to, true)
}

pub(super) fn copy_dir(from: &Path, to: &Path, skip_exact: bool) -> Result<()> {
    let canonical_from = fs::canonicalize(from).map_err(|e| e.to_string())?;
    let resolved_to = resolve_path(to)?;
    if let Ok(rel) = resolved_to.strip_prefix(&canonical_from) {
        let under_exact = skip_exact
            && rel
                .components()
                .next()
                .is_some_and(|component| component.as_os_str() == ".exact");
        if !under_exact {
            return Err(
                "cannot copy a directory into itself; choose an output directory outside the source"
                    .into(),
            );
        }
    }
    copy_entries(from, to, skip_exact)
}

fn resolve_path(path: &Path) -> Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(path)
    };
    let mut resolved = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::Prefix(prefix) => resolved.push(prefix.as_os_str()),
            std::path::Component::RootDir => resolved.push(component.as_os_str()),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if resolved.exists() {
                    resolved = fs::canonicalize(&resolved).map_err(|e| e.to_string())?;
                }
                resolved.pop();
            }
            std::path::Component::Normal(part) => {
                resolved.push(part);
                if resolved.exists() {
                    resolved = fs::canonicalize(&resolved).map_err(|e| e.to_string())?;
                }
            }
        }
    }
    Ok(resolved)
}

fn copy_entries(from: &Path, to: &Path, skip_exact: bool) -> Result<()> {
    fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(from).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let file_type = entry.file_type().map_err(|e| e.to_string())?;
        if file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        if skip_exact && name == ".exact" {
            continue;
        }
        let path = entry.path();
        let target = to.join(&name);
        if file_type.is_dir() {
            copy_entries(&path, &target, skip_exact)?;
        } else if file_type.is_file() {
            fs::copy(&path, &target).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
fn reject_swift(app: &Path, directory: &Path) -> Result<()> {
    for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("app input is not UTF-8")?;
        if name.starts_with('.') || ["target", "node_modules"].contains(&name) {
            continue;
        }
        if path.is_symlink() {
            continue;
        }
        if path.is_dir() {
            reject_swift(app, &path)?;
        } else if path.extension().and_then(|s| s.to_str()) == Some("swift") {
            return Err(format!("prebuilt iOS development host cannot load app-owned Swift `{}`; supply a native development extension or remove that input", path.strip_prefix(app).map_err(|e| e.to_string())?.display()).into());
        }
    }
    Ok(())
}

#[derive(Default)]
struct Admission(Vec<(Failure, exact_diag::Diagnostic)>);

impl Admission {
    fn push(&mut self, original: Failure, located: String) {
        self.0.push((
            original,
            crate::failure::check_failed(located, &["exact", "open", "ios", "/"]),
        ));
    }

    fn finish(mut self) -> Result<()> {
        match self.0.len() {
            0 => Ok(()),
            1 => Err(self.0.pop().unwrap().0),
            _ => Err(Failure::Admission(
                self.0.into_iter().map(|(_, record)| record).collect(),
            )),
        }
    }
}

/// Run every plan admission check before selecting or linking a resident host.
pub(super) fn admit(
    plan: &exact_plan::Plan,
    map: &contract::SourceMap,
    source_app: &Path,
    data_app: &Path,
    worker_target: Option<&Path>,
) -> Result<(crate::selection::CanvasSelection, Vec<u8>)> {
    let mut admission = Admission::default();
    let canvas = crate::selection::resident_canvas(plan, data_app, worker_target)?;
    let qualified = inspect(plan, map, source_app, canvas, &mut admission);
    admission.finish()?;
    Ok(qualified)
}

fn inspect(
    plan: &exact_plan::Plan,
    map: &contract::SourceMap,
    source_app: &Path,
    mut canvas: crate::selection::CanvasSelection,
    admission: &mut Admission,
) -> (crate::selection::CanvasSelection, Vec<u8>) {
    let located = |node, finding: &str| {
        let message = finding.replace('\n', " ");
        if let Some((file, (start, _))) = map.node(node) {
            let file = file.strip_prefix(source_app).unwrap_or(file);
            format!("{}:{}:{}: {message}", file.display(), start.line, start.col)
        } else {
            message
        }
    };
    let command = sharing::command_refusal(plan, !canvas.drawers.is_empty(), false);
    let placement = exact_apple_stamp::classify::unlinked_list_placement(plan);
    let wake = exact_apple_stamp::classify::unlinked_wakelock(plan);
    for (_, message) in [command, placement, wake].into_iter().flatten() {
        admission.push(message.into(), message.into());
    }
    if button_metrics::sized(plan) {
        let message = button_metrics::UNSUPPORTED;
        admission.push(message.into(), message.into());
    }
    if swift_hooks::needs_gesture_bridge(plan) {
        let message = "Gesture programs, drag handles and reorder lists require a per-app iOS gesture bridge. Build a standalone app with `exact-apple-tool build simulator core --app <path/to/app.contract>`.";
        admission.push(
            Failure::finding(message, &["exact", "open", "ios", "/"]),
            message.into(),
        );
    }
    let styles =
        crate::selection::style_refusals_for_product(plan, false, !canvas.drawers.is_empty());
    for (node, name) in styles {
        let original = format!(
            "UIKit cannot present {:?}; remove those styles or add their scene and applier translation",
            [(node, name)]
        );
        let message = format!(
            "UIKit cannot present {name} on plan node {node}; remove the style or add its scene and applier translation"
        );
        admission.push(original.into(), located(node as usize, &message));
    }
    let canvas_original = canvas.single_refusal.take();
    for (node, message) in std::mem::take(&mut canvas.refusals) {
        let original = Failure::finding(
            canvas_original.as_deref().unwrap_or(&message),
            &["exact", "open", "ios", "/"],
        );
        admission.push(original, located(node, &message));
    }
    if !canvas.drawers.is_empty() {
        for (node, row) in plan.nodes.iter().enumerate() {
            if row.node_type == exact_schema::NodeType::Svg as u8 {
                let message =
                    "this Canvas 2D catalogue has no Svg companion; separate those compositions";
                admission.push(
                    message.into(),
                    located(node, &format!("{message} (plan node {node})")),
                );
            }
        }
        if exact_core_link::plan_uses_material(plan) {
            let message =
                "plans combining Canvas and native glass/materials are not yet supported on Apple";
            admission.push(message.into(), message.into());
        }
        if exact_core_link::plan_uses_video(plan) {
            let message = "plans combining Canvas and <video> are not yet supported on Apple";
            admission.push(message.into(), message.into());
        }
        if exact_core_link::plan_uses_native_tab_bar(plan) {
            let message =
                "plans combining Canvas and native UITabBarController are not yet supported on Apple";
            admission.push(message.into(), message.into());
        }
        if exact_core_link::plan_uses_refresh(plan) {
            let message =
                "plans combining Canvas and pull-to-refresh are not yet supported on Apple";
            admission.push(message.into(), message.into());
        }
    }
    let vector = exact_apple_stamp::vectors::bake(plan).unwrap_or_else(|error| {
        let message = format!("SVG bake refused: {error}");
        admission.push(error.into(), message);
        Vec::new()
    });
    (canvas, vector)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resident_preflight_admits_canvas_with_explicit_no_material_and_refuses_active_or_dynamic() {
        let fixture = crate::root().join("apple/tool/tests/canvas/resident");
        let dir = crate::root().join(format!(
            "target/lane/resident-canvas-material-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cleanup = || {
            let _ = fs::remove_dir_all(&dir);
        };
        let result = (|| -> Result<()> {
            fs::copy(fixture.join("app.json"), dir.join("app.json")).map_err(|e| e.to_string())?;
            crate::tests::link_directory(fixture.join("data"), dir.join("data"))
                .map_err(|e| e.to_string())?;
            let contract_path = dir.join("app.contract");

            // 1. Baseline Canvas app is admitted.
            fs::write(
                &contract_path,
                r##"component App
  view
    column
      canvas surface=rectangle(36, "#d02020") width=100 height=32
"##,
            )
            .map_err(|e| e.to_string())?;
            Resident::preflight("canvas-base", &dir)?;

            let snapshot = dir.join(".exact/capture");
            copy(&dir, &snapshot)?;
            assert!(!snapshot.join("data").exists());
            let stamp = prebuilt::stamp_with(
                "canvas-base",
                || Err("captured Canvas reached publication".into()),
                &snapshot.join("app.contract"),
                &dir,
                |_| Ok(()),
                None,
                None,
            );
            let message = stamp.err().unwrap().to_string();
            assert!(
                message.contains("captured Canvas reached publication"),
                "{message}"
            );
            assert!(!dir.join("canvas-workers").exists());
            assert!(!snapshot.join(".exact").exists());

            // 2. Explicit `backgroundMaterial="none"` on parent preserves admission.
            fs::write(
                &contract_path,
                r##"component App
  view
    column backgroundMaterial="none"
      canvas surface=rectangle(36, "#d02020") width=100 height=32
"##,
            )
            .map_err(|e| e.to_string())?;
            Resident::preflight("canvas-none", &dir)?;

            // 3. Active `backgroundMaterial="glass"` is still refused.
            fs::write(
                &contract_path,
                r##"component App
  view
    column backgroundMaterial="glass"
      canvas surface=rectangle(36, "#d02020") width=100 height=32
"##,
            )
            .map_err(|e| e.to_string())?;
            let glass_err = Resident::preflight("canvas-glass", &dir)
                .expect_err("Canvas + glass material must be refused")
                .to_string();
            assert!(
                glass_err.contains(
                    "plans combining Canvas and native glass/materials are not yet supported on Apple"
                ),
                "{glass_err}"
            );

            // 4. Dynamic state-bound `backgroundMaterial` is still conservatively refused.
            fs::write(
                &contract_path,
                r##"component App
  state on = false
  view
    column backgroundMaterial=(on ? "glass" : "none")
      canvas surface=rectangle(36, "#d02020") width=100 height=32
"##,
            )
            .map_err(|e| e.to_string())?;
            let dynamic_err = Resident::preflight("canvas-dyn", &dir)
                .expect_err("Canvas + dynamic material must be refused")
                .to_string();
            assert!(
                dynamic_err.contains(
                    "plans combining Canvas and native glass/materials are not yet supported on Apple"
                ),
                "{dynamic_err}"
            );

            // 5. Standalone build preflight also refuses Canvas + active/dynamic material
            //    and passes Canvas + explicit `backgroundMaterial="none"` past material checks.
            let standalone = |src: &str| -> Result<Product> {
                fs::write(&contract_path, src).map_err(|e| e.to_string())?;
                build_app_from(
                    Options {
                        simulator: true,
                        development: false,
                        reference: false,
                    },
                    "canvas-material-standalone",
                    &contract_path,
                )
            };
            let standalone_glass = standalone(
                r##"component App
  view
    column backgroundMaterial="glass"
      canvas surface=rectangle(36, "#d02020") width=100 height=32
"##,
            )
            .expect_err("standalone Canvas + glass material must be refused")
            .to_string();
            assert!(
                standalone_glass.contains(
                    "plans combining Canvas and native glass/materials are not yet supported on Apple"
                ),
                "{standalone_glass}"
            );
            let standalone_dyn = standalone(
                r##"component App
  state on = false
  view
    column backgroundMaterial=(on ? "glass" : "none")
      canvas surface=rectangle(36, "#d02020") width=100 height=32
"##,
            )
            .expect_err("standalone Canvas + dynamic material must be refused")
            .to_string();
            assert!(
                standalone_dyn.contains(
                    "plans combining Canvas and native glass/materials are not yet supported on Apple"
                ),
                "{standalone_dyn}"
            );
            // Guard against building a real macOS app bundle if this test runs on macOS:
            // adding an unsupported style triggers the style refusal only *after* the Canvas+material
            // refusal check would have pushed its own message.
            let standalone_none = standalone(
                r##"component App
  view
    column backgroundMaterial="none"
      text "Probe" corner-shape="bevel"
      canvas surface=rectangle(36, "#d02020") width=100 height=32
"##,
            )
            .expect_err("probe style refusal stops before linking")
            .to_string();
            assert!(
                standalone_none.contains("corner_shape")
                    && !standalone_none
                        .contains("plans combining Canvas and native glass/materials"),
                "standalone Canvas with backgroundMaterial=\"none\" must not trip material refusal: {standalone_none}"
            );
            Ok(())
        })();
        cleanup();
        result.unwrap();
    }
}
