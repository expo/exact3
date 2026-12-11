//! Compiles the availability shim and prebaked indexed-indirect clamp kernel on
//! Apple targets, at the executor's admitted minimum system (LLP 1187 D2, D7).
use std::{
    path::{Path, PathBuf},
    process::Command,
};

fn run_metal_tool(sdk: &str, args: &[&str]) {
    let mut command = match std::env::var_os("EXACT_METAL_TOOLCHAIN") {
        Some(tools) => {
            let key = format!("EXACT_METAL_SDK_{}", sdk.to_uppercase());
            println!("cargo:rerun-if-env-changed={key}");
            let root = std::env::var_os(&key).unwrap_or_else(|| {
                panic!(
                    "EXACT_METAL_TOOLCHAIN is set and {key} is not; \
                     fix: set it to `xcrun --sdk {sdk} --show-sdk-path`"
                )
            });
            let (tool, rest) = args.split_first().expect("Metal tool name");
            let mut command = Command::new(Path::new(&tools).join(tool));
            command.args(rest).env("SDKROOT", root);
            command
        }
        None => {
            let mut command = Command::new("xcrun");
            command.args(["--sdk", sdk]).args(args);
            command
        }
    };
    let output = command
        .output()
        .unwrap_or_else(|e| panic!("failed to run Metal tool {sdk} {args:?}: {e}"));
    if !output.status.success() {
        panic!(
            "Metal tool --sdk {sdk} {} failed ({}): {}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn compile_clamp_kernel(os: &str, sim: bool, macabi: bool) {
    let (sdk, platform, deployment) = if macabi {
        ("macosx", "macos", "-mmacosx-version-min=13.0")
    } else {
        match (os, sim) {
            ("macos", _) => ("macosx", "macos", "-mmacosx-version-min=13.0"),
            ("ios", false) => ("iphoneos", "ios", "-mios-version-min=16.0"),
            ("ios", true) => ("iphonesimulator", "ios", "-mios-simulator-version-min=16.0"),
            ("tvos", false) => ("appletvos", "ios", "-mtvos-version-min=16.0"),
            ("tvos", true) => (
                "appletvsimulator",
                "ios",
                "-mtvos-simulator-version-min=16.0",
            ),
            ("visionos", false) => ("xros", "ios", "--target=air64-apple-xros1.0"),
            ("visionos", true) => (
                "xrsimulator",
                "ios",
                "--target=air64-apple-xros1.0-simulator",
            ),
            (other, _) => panic!("no admitted Metal SDK for {other}"),
        }
    };
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let src = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("shim/clamp_indirect.metal");
    let air = out_dir.join("clamp_indirect.air");
    let lib = out_dir.join("clamp_indirect.metallib");
    let std_flag = format!("-std={platform}-metal2.4");
    let src_s = src.to_str().expect("UTF-8 source path");
    let air_s = air.to_str().expect("UTF-8 air path");
    let lib_s = lib.to_str().expect("UTF-8 metallib path");
    run_metal_tool(
        sdk,
        &["metal", &std_flag, deployment, "-c", src_s, "-o", air_s],
    );
    run_metal_tool(sdk, &["metallib", air_s, "-o", lib_s]);
}

fn main() {
    println!("cargo::rustc-check-cfg=cfg(exact_baked_shaders)");
    println!("cargo::rustc-check-cfg=cfg(exact_world_snapshot)");
    println!("cargo:rerun-if-changed=shim/availability.c");
    println!("cargo:rerun-if-changed=shim/clamp_indirect.metal");
    println!("cargo:rerun-if-env-changed=EXACT_METAL_TOOLCHAIN");
    if std::env::var("CARGO_CFG_TARGET_VENDOR").as_deref() != Ok("apple") {
        return;
    }
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    let abi = std::env::var("CARGO_CFG_TARGET_ABI").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let sim = abi == "sim" || env == "sim";
    let macabi = abi == "macabi" || env == "macabi";
    let minimum = if macabi {
        "-mmacosx-version-min=13.0"
    } else {
        match (os.as_str(), sim) {
            ("macos", _) => "-mmacosx-version-min=13.0",
            ("ios", false) => "-mios-version-min=16.0",
            ("ios", true) => "-mios-simulator-version-min=16.0",
            ("tvos", false) => "-mtvos-version-min=16.0",
            ("tvos", true) => "-mtvos-simulator-version-min=16.0",
            ("visionos", false) => "-mxros-version-min=1.0",
            ("visionos", true) => "-mxros-simulator-version-min=1.0",
            (other, _) => panic!("no admitted minimum for {other}"),
        }
    };
    cc::Build::new()
        .file("shim/availability.c")
        .flag(minimum)
        .compile("exact_gpu_metal_availability");
    println!("cargo:rustc-link-lib=framework=QuartzCore");
    compile_clamp_kernel(&os, sim, macabi);
}
