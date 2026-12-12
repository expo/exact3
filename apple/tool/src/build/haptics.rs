//! Compile an app's Apple cue bindings and stage just the referenced bundle resources.

use exact_apple_stamp::fs_confined;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Debug, Default)]
pub(crate) struct Patterns {
    cues: BTreeMap<String, String>,
    files: BTreeMap<String, Vec<u8>>,
    audio: bool,
}

impl Patterns {
    pub(crate) fn read(app: &Path, manifest: &Value) -> Result<Self, String> {
        let mut patterns = Self::default();
        let Some(bindings) = manifest.pointer("/apple/haptics") else {
            return Ok(patterns);
        };
        for (kind, path) in bindings
            .as_object()
            .ok_or("apple.haptics must map cues to AHAP paths")?
        {
            let key = format!("apple.haptics.{kind}");
            if !exact_plan::HAPTIC_KINDS.contains(&kind.as_str()) {
                return Err(format!(
                    "{key}: choose a cue from {}",
                    exact_plan::HAPTIC_KINDS.join(", ")
                ));
            }
            let file = path
                .as_str()
                .filter(|p| p.ends_with(".ahap"))
                .ok_or_else(|| format!("{key}: use a .ahap file under haptics/"))?;
            let cue = if kind == "impact" {
                "impact-medium"
            } else {
                kind
            };
            if patterns.cues.insert(cue.into(), file.into()).is_some() {
                return Err(
                    "apple.haptics: impact and impact-medium name the same cue; bind it once"
                        .into(),
                );
            }
            let bytes = resource(app, file).map_err(|e| format!("{key}: {e}"))?;
            let validated =
                super::ahap::validate(&bytes).map_err(|e| format!("{key} ({file}): {e}"))?;
            patterns.audio |= validated.audio;
            for audio in validated.waveforms {
                let data = resource(app, &audio)
                    .map_err(|e| format!("{key} ({file}) EventWaveformPath: {e}"))?;
                patterns.files.insert(audio, data);
            }
            patterns.files.insert(file.into(), bytes);
        }
        Ok(patterns)
    }

    pub(super) fn stage(&self, bundle: &Path) -> Result<(), String> {
        let dir = bundle.join("haptics");
        if dir.exists() {
            fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
        }
        for (name, bytes) in &self.files {
            fs_confined::write_file_mode(&bundle.join(name), bytes, false)
                .map_err(|e| format!("cannot stage {name}: {e}"))?;
        }
        Ok(())
    }
}

// Both paths are bundle-relative. A symlink at any depth could import undeclared files.
fn resource(app: &Path, name: &str) -> Result<Vec<u8>, String> {
    if !name.starts_with("haptics/")
        || name.contains(['\\', ':'])
        || name.chars().any(char::is_control)
    {
        return Err(format!("use a relative path under haptics/ for {name:?}"));
    }
    fs_confined::join_confined(app, Path::new(name))
        .and_then(|file| fs_confined::read_no_follow(&file))
        .map_err(|e| format!("check {name:?} under haptics/: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MIXED: &str = r#"{"Version":1,"Pattern":[
        {"Event":{"Time":0,"EventType":"HapticTransient"}},
        {"Event":{"Time":0,"EventType":"AudioCustom","EventWaveformPath":"haptics/tap.wav"}}
    ]}"#;

    fn manifest(path: &str) -> Value {
        json!({"apple":{"haptics":{"success":path}}})
    }

    #[test]
    fn stage_only_declared_patterns_and_their_bundle_relative_audio() {
        let app = tempfile::tempdir().unwrap();
        let bundle = tempfile::tempdir().unwrap();
        let dir = app.path().join("haptics");
        fs::create_dir_all(dir.join("effects")).unwrap();
        fs::write(dir.join("tap.wav"), b"audio").unwrap();
        fs::write(dir.join("effects/tap.ahap"), MIXED).unwrap();
        fs::write(dir.join("unused.ahap"), "unused").unwrap();
        let path = "haptics/effects/tap.ahap";
        let config = Patterns::read(app.path(), &manifest(path)).unwrap();
        assert_eq!(config.cues["success"], path);
        assert!(config.audio);
        config.stage(bundle.path()).unwrap();
        assert_eq!(fs::read_to_string(bundle.path().join(path)).unwrap(), MIXED);
        assert_eq!(
            fs::read(bundle.path().join("haptics/tap.wav")).unwrap(),
            b"audio"
        );
        assert!(!bundle.path().join("haptics/unused.ahap").exists());
        Patterns::read(app.path(), &json!({}))
            .unwrap()
            .stage(bundle.path())
            .unwrap();
        assert!(!bundle.path().join("haptics").exists());
    }

    #[test]
    fn seeded_haptics_reject_unbound_cues_and_unsafe_or_missing_resources() {
        let app = tempfile::tempdir().unwrap();
        let dir = app.path().join("haptics");
        fs::create_dir(&dir).unwrap();
        let file = dir.join("tap.ahap");
        fs::write(&file, MIXED).unwrap();
        let refused = |config: Value, key: &str| {
            let error = Patterns::read(app.path(), &config).unwrap_err();
            assert!(error.contains(key), "{error}");
        };
        refused(
            json!({"apple":{"haptics":{"fanfare":"haptics/tap.ahap"}}}),
            "fanfare",
        );
        for bad in [
            "../tap.ahap",
            "haptics/../tap.ahap",
            "/tap.ahap",
            "haptics/x.txt",
            "haptics/missing.ahap",
        ] {
            refused(manifest(bad), "success");
        }
        let valid = || manifest("haptics/tap.ahap");
        refused(valid(), "haptics/tap.wav");
        for bad in ["../tap.wav", "haptics/../tap.wav", "file:///tmp/tap.wav"] {
            fs::write(&file, MIXED.replace("haptics/tap.wav", bad)).unwrap();
            refused(valid(), bad);
        }
        #[cfg(unix)]
        {
            fs::write(&file, MIXED).unwrap();
            fs::write(app.path().join("outside.wav"), b"private").unwrap();
            std::os::unix::fs::symlink("../outside.wav", dir.join("tap.wav")).unwrap();
            refused(valid(), "haptics/tap.wav");
            std::os::unix::fs::symlink("..", dir.join("escape")).unwrap();
            refused(manifest("haptics/escape/haptics/tap.ahap"), "escape");
        }
    }
}
