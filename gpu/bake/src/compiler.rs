use crate::reflect::TRANSLATOR;
use exact_gpu_manifest::{MANIFEST_VERSION, MetalAbi, MetalMathMode, MetalTarget};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) const MSL_VERSION: (u8, u8) = (2, 4);

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> io::Result<Self> {
        for n in 0.. {
            let path =
                std::env::temp_dir().join(format!("exact-gpu-bake-{}-{n}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn xcrun(dir: &Path, sdk: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new("xcrun")
        .args(["--sdk", sdk])
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|e| format!("xcrun {sdk} {args:?}: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "xcrun --sdk {sdk} {} ({}): {}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(crate) fn compile(
    msl: &str,
    target: MetalTarget,
    math_mode: MetalMathMode,
) -> Result<(MetalAbi, Vec<u8>), String> {
    let (sdk, deployment, min_os) = match target {
        MetalTarget::MacOs => ("macosx", "macosx", "14.0"),
        MetalTarget::Ios => ("iphoneos", "ios", "17.0"),
        MetalTarget::IosSimulator => ("iphonesimulator", "ios-simulator", "17.0"),
        MetalTarget::Tvos => ("appletvos", "tvos", "17.0"),
        MetalTarget::TvosSimulator => ("appletvsimulator", "tvos-simulator", "17.0"),
        MetalTarget::VisionOs => ("xros", "xros", "1.0"),
        MetalTarget::VisionOsSimulator => ("xrsimulator", "xros-simulator", "1.0"),
    };
    let dir = TempDir::new().map_err(|e| e.to_string())?;
    let dir = &dir.0;
    let compiler = xcrun(dir, sdk, &["metal", "--version"])?;
    let compiler_version = compiler
        .lines()
        .next()
        .ok_or("missing Metal compiler version")?
        .into();
    fs::write(dir.join("shader.metal"), msl).map_err(|e| e.to_string())?;
    let platform = if target == MetalTarget::MacOs {
        "macos"
    } else {
        "ios"
    };
    let lang = format!("-std={platform}-metal{}.{}", MSL_VERSION.0, MSL_VERSION.1);
    let deployment = match target {
        MetalTarget::VisionOs => format!("--target=air64-apple-xros{min_os}"),
        MetalTarget::VisionOsSimulator => format!("--target=air64-apple-xros{min_os}-simulator"),
        _ => format!("-m{deployment}-version-min={min_os}"),
    };
    let mut args = vec!["metal", &lang, &deployment, "-fpreserve-invariance"];
    if math_mode == MetalMathMode::Safe {
        args.push("-fno-fast-math");
    }
    args.extend(["-c", "shader.metal", "-o", "shader.air"]);
    xcrun(dir, sdk, &args)?;
    xcrun(
        dir,
        sdk,
        &["metallib", "shader.air", "-o", "shader.metallib"],
    )?;
    let bytes = fs::read(dir.join("shader.metallib")).map_err(|e| e.to_string())?;
    let abi = MetalAbi {
        manifest_version: MANIFEST_VERSION,
        target,
        min_os: min_os.into(),
        msl_version: MSL_VERSION,
        math_mode,
        preserve_invariance: true,
        bounds_check_policy: "restrict".into(),
        translator_version: TRANSLATOR.into(),
        compiler_version,
    };
    Ok((abi, bytes))
}
