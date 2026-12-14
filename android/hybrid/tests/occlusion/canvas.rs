use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub struct Canvas {
    directory: PathBuf,
    android: PathBuf,
}

impl Drop for Canvas {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

impl Canvas {
    pub fn compile() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let host = root.join("app/src/main/java/exact/android");
        let sdk = env::var_os("ANDROID_HOME")
            .or_else(|| env::var_os("ANDROID_SDK_ROOT"))
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env::var_os("HOME").unwrap()).join("Library/Android/sdk")
            });
        let android = sdk.join("platforms/android-36/android.jar");
        assert!(android.is_file(), "missing {}", android.display());
        let nanos = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let directory =
            env::temp_dir().join(format!("exact-canvas-{}-{nanos}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let canvas = Self { directory, android };
        let studio = Path::new(
            "/Applications/Android Studio.app/Contents/plugins/Kotlin/kotlinc/bin/kotlinc",
        );
        let compiler = env::var_os("KOTLINC")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                if studio.is_file() {
                    studio.to_owned()
                } else {
                    "kotlinc".into()
                }
            });
        let mut compile = Command::new(compiler);
        compile
            .args(["-jvm-target", "17", "-cp"])
            .arg(&canvas.android);
        // Use the same no-image host selection as the canvas accessibility probe.
        for entry in fs::read_dir(&host).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|ext| ext == "kt") && !path.ends_with("Tier2Shaper.kt")
            {
                compile.arg(path);
            }
        }
        let source = fs::read_to_string(host.join("CanvasHitTest.kt")).unwrap();
        for (name, from, to) in [
            ("transparent", "node.bgColor == 0 && ", ""),
            (
                "overflow",
                "if (!inside && (node.isScrollable || node.clipEnabled || node.id !in scene.gestureAncestors)) return false",
                "if (!inside && !node.isScrollable && (node.clipEnabled || node.id !in scene.gestureAncestors)) return false",
            ),
            ("exposed", "node.isCovered || ", ""),
        ] {
            assert_eq!(source.matches(from).count(), 1, "{name} hit-test seed");
            let staged = canvas.directory.join(format!("{name}.kt"));
            let body = source.strip_prefix("package exact.android\n").unwrap();
            let mut mutated = body.replacen(from, to, 1);
            if name == "exposed" {
                // A covered route is also inert, including during parent hit assignment.
                assert_eq!(mutated.matches("node.inert").count(), 3);
                mutated = mutated.replace("node.inert", "false");
            }
            let package = format!("package exact.android.{name}\nimport exact.android.*");
            fs::write(&staged, format!("{package}\n{mutated}")).unwrap();
            compile.arg(staged);
        }
        let status = compile
            .arg(root.join("tests/jvm/PointerOcclusion.kt"))
            .args(["-include-runtime", "-d"])
            .arg(canvas.jar())
            .status()
            .unwrap();
        assert!(
            status.success(),
            "compile the Android hit testers: {status}"
        );
        canvas
    }

    fn jar(&self) -> PathBuf {
        self.directory.join("canvas.jar")
    }

    pub fn hit(&self, deltas: &[Vec<u8>], point: (f32, f32), variant: &str) -> Option<(u32, u32)> {
        let mut child = Command::new("java")
            .arg("-cp")
            .arg(env::join_paths([self.jar(), self.android.clone()]).unwrap())
            .args(["exact.android.PointerOcclusionKt", variant])
            .arg(point.0.to_string())
            .arg(point.1.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input
            .write_all(&(deltas.len() as u32).to_be_bytes())
            .unwrap();
        for bytes in deltas {
            input
                .write_all(&(bytes.len() as u32).to_be_bytes())
                .unwrap();
            input.write_all(bytes).unwrap();
        }
        drop(input);
        let result = child.wait_with_output().unwrap();
        assert!(
            result.status.success(),
            "Android hit test: {}",
            result.status
        );
        let text = String::from_utf8(result.stdout).unwrap();
        let (id, generation) = text.trim().split_once(' ').unwrap();
        let hit = (id.parse().unwrap(), generation.parse().unwrap());
        (hit.0 != 0).then_some(hit)
    }
}
