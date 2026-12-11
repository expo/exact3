//! Pay-for-use HTML `<video>` / `<audio>` playback and gallery/route transition support.
//! Emits zero bytes on plans with no `NodeType::Video` nodes (`P9`, `P12`).
use crate::{
    expr::{lower, Scope},
    plan::Plan,
    projection::props,
};
use exact_kernel_style::{NodeType, PropId};
use exact_plan::{BindingKind, NodesRow};

#[derive(Clone, Default)]
pub(crate) struct Media {
    pub(crate) enabled: bool,
}

impl Media {
    pub(crate) fn detect(plan: &exact_plan::Plan) -> Self {
        let enabled = plan
            .nodes
            .iter()
            .any(|node| node.node_type == NodeType::Video as u8);
        Self { enabled }
    }

    pub(crate) fn init(plan: &mut Plan, census: &mut crate::census::Census) {
        let media = Self::detect(plan);
        if !media.enabled {
            return;
        }
        plan.facts.media = media.clone();
        census.media = media;
    }

    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }
}

/// Emit the `,media:{...}` live row field for a `NodeType::Video` (`<video>` / `<audio>`) node
/// so `mediaSync(node, row.media)` synchronizes controlled playback props and route/gallery
/// visibility state on every mount and commit.
pub(crate) fn row_field(plan: &Plan, node: &NodesRow, scope: &Scope) -> Result<String, String> {
    if !plan.facts.media.enabled() || node.node_type != NodeType::Video as u8 {
        return Ok(String::new());
    }
    let mut entries = Vec::new();
    for bid in node.bindings.iter() {
        let b = plan.binding(bid);
        if b.kind != BindingKind::Prop {
            continue;
        }
        let Some(prop) = PropId::from_wire(b.id) else {
            continue;
        };
        let key = match prop {
            PropId::Src => "src",
            PropId::Muted => "muted",
            PropId::Paused => "paused",
            PropId::Volume => "volume",
            PropId::PlaybackRate => "playbackRate",
            PropId::CurrentTime => "currentTime",
            PropId::PreservesPitch => "preservesPitch",
            PropId::PlaybackVisibilityThreshold => "playbackVisibilityThreshold",
            PropId::Disablepictureinpicture => "disablepictureinpicture",
            PropId::AllowsPictureInPicturePlayback => "allowsPictureInPicturePlayback",
            _ => continue,
        };
        let value = lower(plan, b.expr, scope)?;
        let expr = if prop == PropId::Src {
            match serde_json::from_str::<String>(&value) {
                Ok(source) => {
                    props::media_url(&source)?;
                    crate::resource::quote(&crate::assets::url_for(plan, &source))
                }
                Err(_) => format!("$media({value})"),
            }
        } else {
            value
        };
        entries.push(format!("{key}:{expr}"));
    }
    Ok(format!(",media:{{{}}}", entries.join(",")))
}

/// Inline media controller runtime emitted only when `plan.facts.media.enabled()`.
pub(crate) fn runtime(plan: &Plan) -> String {
    if !plan.facts.media.enabled() {
        return String::new();
    }
    include_str!("media.js")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("//"))
        .collect::<String>()
}

/// Wire `pagehide` teardown into the transactional runtime when media is active.
pub(crate) fn wire(plan: &Plan, mut runtime: String) -> Result<String, String> {
    if !plan.facts.media.enabled() {
        return Ok(runtime);
    }
    runtime = crate::active::events::replace_once(
        &runtime,
        "addEventListener('pagehide',event=>{if(event.persisted)return;hidden=true;",
        "addEventListener('pagehide',event=>{if(event.persisted)return;hidden=true;mediaDestroyAll();",
    )?;
    Ok(runtime)
}

/// Combine optional `mediaSyncAll()` with `routeSplitCommit()` and `documentHead()` after-patch hooks.
pub(crate) fn after_patch(head_nonempty: bool, split: bool, media: bool) -> &'static str {
    match (split, head_nonempty, media) {
        (true, false, false) => "if(parent===r)routeSplitCommit();",
        (true, true, false) => "if(parent===r){routeSplitCommit();documentHead();}",
        (true, false, true) => "if(parent===r){routeSplitCommit();mediaSyncAll();}",
        (true, true, true) => "if(parent===r){routeSplitCommit();mediaSyncAll();documentHead();}",
        (false, false, true) => "if(parent===r)mediaSyncAll();",
        (false, true, true) => "if(parent===r){mediaSyncAll();documentHead();}",
        (false, _, false) => "",
    }
}

/// Append adoption hooks for worlds, media, and app-owned native views.
pub(crate) fn push_adopt_hooks(plan: &Plan, adopt_site: &mut String) {
    if plan.facts.worlds.enabled() {
        adopt_site.push_str("if(row.world)worldMount(node,row.world);");
    }
    if plan.facts.media.enabled() {
        adopt_site.push_str("if(row.media)mediaSync(node,row.media);");
    }
    if plan.facts.modules.has_views() {
        adopt_site.push_str("if(row.nativeView)$modMountView(node,row.nativeView);");
    }
}

/// Append per-row mount/update hooks for worlds, media, and app-owned native views.
pub(crate) fn push_row_hooks(plan: &Plan, row_hooks: &mut crate::control_emission::RowHooks) {
    if plan.facts.worlds.enabled() {
        row_hooks
            .record
            .push_str("if(row.world)worldMount(node,row.world);");
    }
    if plan.facts.media.enabled() {
        row_hooks
            .record
            .push_str("if(row.media)mediaSync(node,row.media);");
    }
    if plan.facts.modules.has_views() {
        row_hooks.native_views = true;
        row_hooks
            .record
            .push_str("if(row.nativeView)$modMountView(node,row.nativeView);");
    }
}

/// Collect surface retirement calls (`worldUnmount`, `mediaUnmount`, `$modUnmountView`) for removed rows.
pub(crate) fn retire_surface_hooks(plan: &Plan) -> String {
    let mut out = String::new();
    if plan.facts.worlds.enabled() {
        out.push_str("worldUnmount(node);");
    }
    if plan.facts.media.enabled() {
        out.push_str("mediaUnmount(node);");
    }
    if plan.facts.modules.has_views() {
        out.push_str("$modUnmountView(node);");
    }
    out
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn hello_emits_zero_media_runtime() {
        let temp = tempfile::tempdir().unwrap();
        let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello");
        let out = temp.path().join("hello");
        let result = crate::build(&crate::Build {
            app,
            out: out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(!html.contains("mediaSync"));
        assert!(!html.contains("mediaDestroyAll"));
    }

    #[test]
    fn video_hashes_local_assets_and_wires_controlled_playback_runtime() {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("app");
        std::fs::create_dir_all(app.join("assets")).unwrap();
        std::fs::write(
            app.join("app.json"),
            r#"{"name":"Clip","app":{"id":"dev.exact.clip","name":"Clip"}}"#,
        )
        .unwrap();
        std::fs::write(app.join("assets/clip.mp4"), b"fake-mp4-bytes").unwrap();
        std::fs::write(
            app.join("assets/poster.svg"),
            b"<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'></svg>",
        )
        .unwrap();
        std::fs::write(
            app.join("app.contract"),
            r#"component App
  state paused = true
  state current = 0
  action toggle
    paused = !paused
  action onTime(t: number)
    current = t
  view
    column
      video src="assets/clip.mp4" poster="assets/poster.svg" muted=true playsinline=true loop=true paused=paused timeupdate=onTime testId="player" width=320 height=180
      button press=toggle testId="toggle"
        text (paused ? "Play" : "Pause")
"#,
        )
        .unwrap();
        let out = temp.path().join("site");
        let result = crate::build(&crate::Build {
            app,
            out: out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(html.contains("<video"), "{html}");
        assert!(html.contains("mediaSync("), "{html}");
        assert!(html.contains("mediaDestroyAll()"), "{html}");
        assert!(html.contains("mediaUnmount("), "{html}");
        assert!(html.contains("mediaSyncAll()"), "{html}");
        // Local video and poster assets are content-hashed and copied into out/assets/.
        let assets: Vec<_> = std::fs::read_dir(out.join("assets"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            assets
                .iter()
                .any(|f| f.starts_with("clip.") && f.ends_with(".mp4")),
            "{assets:?}"
        );
        assert!(
            assets
                .iter()
                .any(|f| f.starts_with("poster.") && f.ends_with(".svg")),
            "{assets:?}"
        );
    }

    #[test]
    fn media_refuses_javascript_and_data_src_urls() {
        for bad in [
            "javascript:alert(1)",
            "data:video/mp4;base64,AAAA",
            "//evil.example/a.mp4",
        ] {
            assert!(
                crate::projection::props::media_url(bad).is_err(),
                "expected refusal for {bad}"
            );
        }
        assert!(crate::projection::props::media_url("https://example.com/a.mp4").is_ok());
        assert!(crate::projection::props::media_url("assets/a.mp4").is_ok());
    }

    #[test]
    #[ignore = "invoked by web/tests/media-native-views-browser.test.mjs"]
    fn export_site_for_browser_test() {
        let app = std::path::PathBuf::from(std::env::var("EXACT_BROWSER_APP").unwrap());
        let out = std::path::PathBuf::from(std::env::var("EXACT_BROWSER_OUT").unwrap());
        let result = crate::build(&crate::Build {
            app,
            out,
            development: false,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    }
}
