//! Compiler-owned dependency resolution for local development (LLP 1172.008.002 D3).
use crate::{run, run_swift, strings, swift_module_cache, Result};
use std::fs;
use std::path::{Path, PathBuf};

pub(in crate::build) fn cache_flags(out: &Path) -> Result<Vec<String>> {
    let mut command = Vec::new();
    let help = run("xcrun", &strings(&["swiftc", "-help-hidden"]))?;
    let flags = [
        "-explicit-module-build",
        "-cache-compile-job",
        "-cas-path",
        "-pch-output-dir",
    ];
    if flags
        .iter()
        .all(|f| help.split_whitespace().any(|a| a == *f))
    {
        command.extend(strings(&flags[..3]));
        command.push(swift_module_cache(out).join("cas").display().to_string());
        command.extend(["-pch-output-dir".into(), out.display().to_string()]);
    }
    Ok(command)
}

/// Give each optional SDK its own import path. A later build may deselect
/// it without removing other SDKs or exposing private provider modules.
pub(in crate::build) fn sdk_directory(
    out: &Path,
    name: &str,
    host: &mut Vec<String>,
) -> Result<PathBuf> {
    let dir = out.join("HostSDK").join(name);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    host.extend(["-I".into(), dir.display().to_string()]);
    Ok(dir)
}

/// Ask Clang to scan the selected SDK and headers on every invocation. The
/// compiler can replay the object only when that resolution still matches.
pub fn clock_object(out: &Path, args: &[String]) -> Result<PathBuf> {
    let path = out.join("Clock.o");
    let mut command = args.to_vec();
    let help = run("xcrun", &strings(&["clang", "-cc1", "--help"]))?;
    if help.contains("-fcache-compile-job") && help.contains("-fcas-path") {
        command.extend(strings(&[
            "-fdepscan=inline",
            "-Xclang",
            "-fcache-compile-job",
            "-Xclang",
            "-fcas-path",
            "-Xclang",
        ]));
        command.push(
            swift_module_cache(out)
                .join("clang-cas")
                .display()
                .to_string(),
        );
    }
    command.extend(["-o".to_owned(), path.display().to_string()]);
    run("xcrun", &command)?;
    Ok(path)
}

/// Build against the public, resilient declarations alone. In particular the
/// Swift scanner must never prefer a serialized registration implementation
/// over the textual interface or discover private imports of a provider.
pub fn host_object(out: &Path, args: &[String], sources: &[PathBuf]) -> Result<PathBuf> {
    let (command, object) = host_command(out, args, sources)?;
    run_swift(&command, out)?;
    Ok(object)
}

fn host_command(
    out: &Path,
    args: &[String],
    sources: &[PathBuf],
) -> Result<(Vec<String>, PathBuf)> {
    let api = out.join("HostAPI");
    fs::create_dir_all(&api).map_err(|e| e.to_string())?;
    for name in ["ExactModules", "ExactAppModules", "ExactRegistration"] {
        let filename = format!("{name}.swiftinterface");
        let dest = api.join(&filename);
        let bytes = fs::read(out.join(&filename)).map_err(|e| format!("read {filename}: {e}"))?;
        if fs::read(&dest).ok().as_ref() != Some(&bytes) {
            fs::write(dest, bytes).map_err(|e| e.to_string())?;
        }
    }
    let mut command = Vec::new();
    let mut it = args.iter().peekable();
    while let Some(arg) = it.next() {
        command.push(arg.clone());
        if arg == "-I" && it.next_if(|s| Path::new(s) == out).is_some() {
            command.push(api.display().to_string());
            command.extend(strings(&["-Xcc", "-I", "-Xcc"]));
            command.push(out.display().to_string());
        }
    }
    command.extend(sources.iter().map(|s| s.display().to_string()));
    let path = out.join("ExactHost.o");
    command.extend([
        "-emit-object".into(),
        "-o".into(),
        path.display().to_string(),
    ]);
    if !command.iter().any(|arg| arg == "-cache-compile-job") {
        command.extend(cache_flags(out)?);
    }
    Ok((command, path))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::{run, strings};
    use std::fs;

    #[test]
    #[ignore = "uses the installed Swift driver and macOS SDK"]
    fn host_reuse_tracks_transitive_headers_and_private_imports() {
        let work = tempfile::tempdir().unwrap();
        let out = work.path();
        let text = out.to_str().unwrap();
        let src = out.join("Host.swift");
        fs::write(
            &src,
            r#"
import ExactRegistration
#if canImport(LocalSecret)
#error("provider visible to host")
#endif
@main struct App { static func main() { print(answer()) } }
"#,
        )
        .unwrap();
        fs::write(out.join("Bridge.h"), "#include <Indirect.h>\n").unwrap();
        let second = out.join("second");
        fs::create_dir(&second).unwrap();
        let header = |path: &Path, n| {
            fs::write(
                path.join("Indirect.h"),
                format!("static inline int answer(void) {{ return {n}; }}\n"),
            )
            .unwrap()
        };
        header(&second, 1);
        let private = out.join("Secret.swift");
        fs::write(&private, "public enum Secret {}").unwrap();
        for name in [
            "ExactModules",
            "ExactAppModules",
            "ExactRegistration",
            "LocalSecret",
        ] {
            run(
                "xcrun",
                &strings(&[
                    "swiftc",
                    "-swift-version",
                    "6",
                    "-emit-module",
                    "-module-name",
                    name,
                    "-enable-library-evolution",
                    "-emit-module-interface-path",
                    out.join(format!("{name}.swiftinterface")).to_str().unwrap(),
                    "-emit-module-path",
                    out.join(format!("{name}.swiftmodule")).to_str().unwrap(),
                    private.to_str().unwrap(),
                ]),
            )
            .unwrap();
        }
        let flags = strings(&[
            "--sdk",
            "macosx",
            "swiftc",
            "-module-name",
            "ExactHost",
            "-parse-as-library",
            "-whole-module-optimization",
            "-I",
            text,
            "-I",
            second.to_str().unwrap(),
            "-import-objc-header",
            out.join("Bridge.h").to_str().unwrap(),
        ]);
        let help = run("xcrun", &strings(&["swiftc", "-help-hidden"])).unwrap();
        let mut previous = None;
        for n in [1, 1, 2, 3, 3] {
            if n == 2 {
                header(&second, 2);
            }
            if n == 3 {
                header(out, 3);
            }
            let (command, object) = host_command(out, &flags, std::slice::from_ref(&src)).unwrap();
            let trace = command.iter().any(|s| s == "-cache-compile-job")
                && help.split_whitespace().any(|f| f == "-Rcache-compile-job");
            let output = crate::tool_command("xcrun")
                .args(command)
                .arg("-module-cache-path")
                .arg(swift_module_cache(out))
                .args(trace.then_some("-Rcache-compile-job"))
                .current_dir(crate::root())
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{log}");
            if trace {
                let replay = log
                    .lines()
                    .any(|l| l.contains("cache hit for input file") && l.contains("Host.swift"));
                assert_eq!(replay, previous == Some(n), "{log}");
            }
            previous = Some(n);
            let exe = out.join("program");
            run(
                "xcrun",
                &strings(&[
                    "swiftc",
                    object.to_str().unwrap(),
                    "-o",
                    exe.to_str().unwrap(),
                ]),
            )
            .unwrap();
            assert_eq!(run(exe.to_str().unwrap(), &[]).unwrap(), n.to_string());
            fs::write(object, b"bad").unwrap();
        }
        let valid = fs::read(&src).unwrap();
        fs::write(&src, "invalid swift {").unwrap();
        assert!(host_object(out, &flags, std::slice::from_ref(&src)).is_err());
        fs::write(&src, valid).unwrap();
        host_object(out, &flags, &[src]).unwrap();
    }
}
