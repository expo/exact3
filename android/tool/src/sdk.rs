use crate::{Result, MIN_SDK, TARGET_SDK};
use std::ffi::{CString, OsString};
use std::path::{Path, PathBuf};
use std::{env, fs, process::Command};

pub(crate) const RUST_TARGET: &str = "aarch64-linux-android";
const BUILD_TOOLS: &str = "37.0.0";
const NDK: &str = "27.1.12297006";

pub(crate) struct Sdk {
    java_home: PathBuf,
    child_path: OsString,
    pub jar: PathBuf,
    pub aapt2: PathBuf,
    pub d8: PathBuf,
    pub zipalign: PathBuf,
    pub apksigner: PathBuf,
    pub javac: PathBuf,
    pub keytool: PathBuf,
    pub clang: PathBuf,
    pub ar: PathBuf,
    pub strip: PathBuf,
    pub nm: PathBuf,
    pub zip: PathBuf,
    pub cargo: PathBuf,
    pub rust_channel: String,
}

impl Sdk {
    pub fn resolve(workspace: &Path, needs_rust_src: bool) -> Result<Self> {
        Self::resolve_with_platform(workspace, needs_rust_src, false)
    }

    pub fn resolve_allow_newer_platform(workspace: &Path, needs_rust_src: bool) -> Result<Self> {
        Self::resolve_with_platform(workspace, needs_rust_src, true)
    }

    fn resolve_with_platform(
        workspace: &Path,
        needs_rust_src: bool,
        allow_newer_platform: bool,
    ) -> Result<Self> {
        let sdk = env::var_os("ANDROID_HOME")
            .or_else(|| env::var_os("ANDROID_SDK_ROOT"))
            .map(PathBuf::from)
            .or_else(|| {
                env::home_dir().map(|home| {
                    home.join(if cfg!(target_os = "macos") {
                        "Library/Android/sdk"
                    } else {
                        "Android/Sdk"
                    })
                })
            })
            .ok_or("Android SDK is missing; set ANDROID_HOME to the SDK directory")?;
        let sdk = sdk.canonicalize().map_err(|_| {
            format!(
                "Android SDK is missing at {}; set ANDROID_HOME to the SDK directory",
                sdk.display()
            )
        })?;
        let jar = resolve_platform_jar(&sdk, allow_newer_platform)?;
        let tools = sdk.join("build-tools").join(BUILD_TOOLS);
        let build_tools = format!("run sdkmanager 'build-tools;{BUILD_TOOLS}'");
        let ndk = format!("run sdkmanager 'ndk;{NDK}'");
        let host = if cfg!(target_os = "macos") {
            "darwin-x86_64"
        } else {
            "linux-x86_64"
        };
        let ndk_bin = sdk.join(format!("ndk/{NDK}/toolchains/llvm/prebuilt/{host}/bin"));
        let java_home = java_home()?;
        let java_bin = java_home.join("bin");
        let jdk_fix = "set JAVA_HOME to a JDK 17 or newer";
        executable(java_bin.join("java"), jdk_fix)?;
        let cwd = env::current_dir().map_err(|error| format!("resolve PATH: {error}"))?;
        let paths: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .map(|dir| cwd.join(dir))
            .collect();
        let child_path = env::join_paths(std::iter::once(&java_bin).chain(&paths))
            .map_err(|error| format!("put the JDK bin on PATH: {error}"))?;
        Ok(Self {
            java_home,
            child_path,
            jar,
            aapt2: executable(tools.join("aapt2"), &build_tools)?,
            d8: executable(tools.join("d8"), &build_tools)?,
            zipalign: executable(tools.join("zipalign"), &build_tools)?,
            apksigner: executable(tools.join("apksigner"), &build_tools)?,
            javac: executable(java_bin.join("javac"), jdk_fix)?,
            keytool: executable(java_bin.join("keytool"), jdk_fix)?,
            clang: executable(ndk_bin.join(format!("{RUST_TARGET}{MIN_SDK}-clang")), &ndk)?,
            ar: executable(ndk_bin.join("llvm-ar"), &ndk)?,
            strip: executable(ndk_bin.join("llvm-strip"), &ndk)?,
            nm: executable(ndk_bin.join("llvm-nm"), &ndk)?,
            zip: on_path(&paths, "zip")?,
            cargo: on_path(&paths, "cargo")?,
            rust_channel: rust_channel(workspace, needs_rust_src)?,
        })
    }

    pub fn command(&self, executable: &Path) -> Command {
        let mut command = Command::new(executable);
        command.env("JAVA_HOME", &self.java_home);
        command.env("PATH", &self.child_path);
        command
    }
}

pub(super) fn resolve_platform_jar(sdk: &Path, allow_newer: bool) -> Result<PathBuf> {
    let exact = sdk.join(format!("platforms/android-{TARGET_SDK}/android.jar"));
    if exact.is_file() {
        return Ok(exact);
    }
    let missing = || {
        format!(
            "Android SDK platform {TARGET_SDK} is missing; run sdkmanager 'platforms;android-{TARGET_SDK}'"
        )
    };
    if !allow_newer {
        return Err(missing());
    }
    let mut best: Option<(Vec<u32>, String, PathBuf)> = None;
    if let Ok(entries) = fs::read_dir(sdk.join("platforms")) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            let Some(rest) = name_str.strip_prefix("android-") else {
                continue;
            };
            let Some(mut parts) = rest
                .split('.')
                .map(|p| p.parse::<u32>().ok())
                .collect::<Option<Vec<u32>>>()
                .filter(|p| !p.is_empty() && p[0] >= TARGET_SDK)
            else {
                continue;
            };
            while parts.len() > 1 && parts.last() == Some(&0) {
                parts.pop();
            }
            let candidate = entry.path().join("android.jar");
            let key = (parts, name_str.to_owned());
            if candidate.is_file()
                && best.as_ref().is_none_or(|(p, n, _)| {
                    (key.0.as_slice(), key.1.as_str()) > (p.as_slice(), n.as_str())
                })
            {
                best = Some((key.0, key.1, candidate));
            }
        }
    }
    best.map(|(_, _, path)| path).ok_or_else(missing)
}

fn can_execute(path: &Path) -> bool {
    path.is_file()
        && CString::new(path.as_os_str().as_encoded_bytes()).is_ok_and(|path| {
            // The terminated path stays live for the permission query.
            unsafe { libc::access(path.as_ptr(), libc::X_OK) == 0 }
        })
}

fn executable(path: PathBuf, fix: &str) -> Result<PathBuf> {
    if can_execute(&path) {
        Ok(path)
    } else {
        Err(format!(
            "{} is missing or not executable; {fix}",
            path.display()
        ))
    }
}

fn on_path(paths: &[PathBuf], name: &str) -> Result<PathBuf> {
    paths
        .iter()
        .map(|dir| dir.join(name))
        .find(|path| can_execute(path))
        .ok_or_else(|| {
            format!("{name} is missing or not executable; install {name} and add it to PATH")
        })
}

fn rust_channel(workspace: &Path, needs_rust_src: bool) -> Result<String> {
    let pin = fs::read_to_string(workspace.join("rust-toolchain.toml"))
        .map_err(|error| format!("read workspace rust-toolchain.toml: {error}"))?;
    let pin: toml::Value = toml::from_str(&pin)
        .map_err(|error| format!("read workspace Rust toolchain pin: {error}"))?;
    let channel = pin
        .get("toolchain")
        .and_then(|table| table.get("channel"))
        .and_then(toml::Value::as_str)
        .ok_or("workspace Rust toolchain channel is missing; set it in rust-toolchain.toml")?;
    let rustup = env::var_os("RUSTUP_HOME")
        .map(PathBuf::from)
        .or_else(|| env::home_dir().map(|home| home.join(".rustup")))
        .ok_or("Rust toolchains are missing; set RUSTUP_HOME to the rustup directory")?;
    let host = if cfg!(target_os = "macos") {
        "apple-darwin"
    } else {
        "unknown-linux-gnu"
    };
    let toolchain = workspace
        .join(rustup)
        .join(format!("toolchains/{channel}-{}-{host}", env::consts::ARCH));
    let fix = format!("run rustup toolchain install {channel}");
    executable(toolchain.join("bin/cargo"), &fix)?;
    executable(toolchain.join("bin/rustc"), &fix)?;
    let lib = toolchain.join(format!("lib/rustlib/{RUST_TARGET}/lib"));
    let installed = lib.read_dir().is_ok_and(|files| {
        files.flatten().any(|file| {
            let name = file.file_name();
            name.as_encoded_bytes().starts_with(b"libstd-")
                && name.as_encoded_bytes().ends_with(b".rlib")
                && file.path().is_file()
        })
    });
    if !installed {
        return Err(format!(
            "Rust target {RUST_TARGET} is missing for {channel}; run rustup target add --toolchain {channel} {RUST_TARGET}"
        ));
    }
    if needs_rust_src {
        check_rust_src(&toolchain.join("lib/rustlib/src/rust/library"), channel)?;
    }
    Ok(channel.to_owned())
}

pub(super) fn check_rust_src(library: &Path, channel: &str) -> Result<()> {
    check_rust_src_with(library, channel, |file| fs::File::open(file))
}

pub(super) fn check_rust_src_with(
    library: &Path,
    channel: &str,
    mut open: impl FnMut(&Path) -> std::io::Result<fs::File>,
) -> Result<()> {
    let mut readable = |name| {
        let file = library.join(name);
        file.is_file() && open(&file).is_ok()
    };
    if !readable("Cargo.lock") || !readable("std/Cargo.toml") {
        return Err(format!(
            "rust-src is missing for {channel}; run rustup component add rust-src --toolchain {channel}"
        ));
    }
    Ok(())
}

fn java_home() -> Result<PathBuf> {
    let fix = "Java JDK 17 or newer is missing; set JAVA_HOME to a JDK 17 or newer";
    let mut candidates = Vec::new();
    if let Some(path) = env::var_os("JAVA_HOME") {
        candidates.push(PathBuf::from(path));
    } else if cfg!(target_os = "macos") {
        for prefix in ["/opt/homebrew", "/usr/local"] {
            candidates
                .push(Path::new(prefix).join("opt/openjdk@17/libexec/openjdk.jdk/Contents/Home"));
        }
        let registered = "Library/Java/JavaVirtualMachines";
        let directories = [
            Path::new("/").join(registered),
            env::home_dir().unwrap_or_default().join(registered),
        ];
        for directory in directories {
            candidates.extend(installations(&directory).map(|root| root.join("Contents/Home")));
        }
    } else {
        candidates.extend(installations(Path::new("/usr/lib/jvm")));
    }
    candidates
        .into_iter()
        .filter_map(|path| path.canonicalize().ok())
        .find(|path| {
            fs::read_to_string(path.join("release")).is_ok_and(|release| {
                release
                    .lines()
                    .find_map(|line| line.strip_prefix("JAVA_VERSION=\""))
                    .and_then(|version| version.split(['.', '"', '-']).next()?.parse::<u32>().ok())
                    .is_some_and(|major| major >= 17)
            })
        })
        .ok_or_else(|| fix.into())
}

fn installations(directory: &Path) -> impl Iterator<Item = PathBuf> {
    directory
        .read_dir()
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
}

pub(crate) fn run(command: &mut Command, step: &str) -> Result<String> {
    let output = command
        .output()
        .map_err(|error| format!("{step}: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "{step} failed ({}): {}{}",
            output.status, stderr, stdout
        ));
    }
    String::from_utf8(output.stdout).map_err(|error| format!("{step}: {error}"))
}
