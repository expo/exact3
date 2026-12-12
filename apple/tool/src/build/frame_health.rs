//! Frame Health is a session-local Swift link unit. Without the generated overloads
//! the host's generic fallbacks inline away, including the batch completion.
use super::*;

pub(super) fn attach(
    manifest: &contract::Manifest,
    registry: &mut String,
    sources: &mut Vec<PathBuf>,
) -> Result<()> {
    let Some(config) = manifest.json.get("frame_health") else {
        return Ok(());
    };
    match config.get("mode").and_then(|v| v.as_str()) {
        Some("off") => return Ok(()),
        Some("core") => {}
        _ => return Err("Unknown app.json frame_health.mode. Choose \"core\" for local iOS diagnostics or \"off\" to omit them.".into()),
    }
    registry.push('\n');
    registry.push_str(include_str!("../../../frame-health/Hooks.swift"));
    for file in [
        "FrameHealth",
        "FrameSampler",
        "FrameCard",
        "UpdateRecorder",
        "UpdateTimes",
        "PresentationProbe",
        "RenderInventory",
        "TraceRecording",
    ] {
        sources.push(root().join(format!("apple/frame-health/{file}.swift")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_frame_health_mode_does_not_silently_enable_recording() {
        let manifest = contract::Manifest {
            json: serde_json::json!({"frame_health":{"mode":"unknown"}}),
            ..Default::default()
        };
        let mut registry = String::new();
        let mut sources = Vec::new();
        assert!(attach(&manifest, &mut registry, &mut sources).is_err());
        assert!(registry.is_empty() && sources.is_empty());
    }

    #[test]
    fn only_core_links_frame_health() {
        for (json, enabled) in [
            (r#"{}"#, false),
            (r#"{"frame_health":{"mode":"off"}}"#, false),
            (r#"{"frame_health":{"mode":"core"}}"#, true),
        ] {
            let manifest = contract::Manifest {
                json: serde_json::from_str(json).unwrap(),
                ..Default::default()
            };
            let mut registry = String::new();
            let mut sources = vec![];
            attach(&manifest, &mut registry, &mut sources).unwrap();
            assert_eq!(registry.contains("installFrameHealth"), enabled);
            assert_eq!(
                sources.iter().any(|p| p.ends_with("UpdateRecorder.swift")),
                enabled
            );
            assert_eq!(
                sources
                    .iter()
                    .any(|p| p.ends_with("PresentationProbe.swift")),
                enabled
            );
            if !enabled {
                assert!(registry.is_empty() && sources.is_empty());
            }
        }
    }
}
