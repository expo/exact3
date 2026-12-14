//! The Apple adapters' seams, run in macOS executables:
//!
//! - `ExactClipboard.swift`'s `exactClipboardSanitize`, over the C ABI of the Rust sanitizer
//!   linked as a static library, answers every shared vector
//!   (`modules/packages/clipboard/vectors/sanitize.json`) as the Rust sanitizer does
//!   (LLP 1172.008.000 §3.7);
//! - `ExactKeyboard.swift`'s `exactKeyboardOverlap` reports only the part of the keyboard's
//!   end frame inside the window, so the offscreen hide frame reads as no keyboard.
#![forbid(unsafe_code)]

use exact_module_schema::codegen::generate_swift6;
use serde_json::Value as Json;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const MAC_TARGET: &str = "arm64-apple-macos14.0";
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

fn modules_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("modules/")
        .to_path_buf()
}

fn scratch() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("betapkg-s1-seam");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(command: &mut Command) -> Output {
    let out = command
        .output()
        .unwrap_or_else(|e| panic!("{command:?}: {e}"));
    assert!(
        out.status.success(),
        "{command:?} failed:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn chunk(spec: &Json) -> Vec<u8> {
    let data = hex(spec[1].as_str().unwrap());
    let mut out = (data.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(spec[0].as_str().unwrap().as_bytes());
    out.extend_from_slice(&data);
    let crc = exact_pkg_clipboard::crc32_ieee(&out[4..]);
    out.extend_from_slice(&crc.to_be_bytes());
    if spec.get(2).and_then(Json::as_str) == Some("bad-crc") {
        let last = out.len() - 1;
        out[last] ^= 1;
    }
    out
}

/// One PNG vector's input bytes and its expected answer.
fn png_case(v: &Json) -> (Vec<u8>, String) {
    let chunks = v["chunks"].as_array().unwrap();
    let mut input = v["signature"].as_str().map_or(PNG_SIGNATURE.to_vec(), hex);
    for spec in chunks {
        input.extend(chunk(spec));
    }
    input.extend(hex(v["trailing"].as_str().unwrap_or("")));
    let cut = v["truncate"].as_u64().unwrap_or(0) as usize;
    input.truncate(input.len() - cut);
    let expected = match v["error"].as_str() {
        Some(code) => format!("!{code}"),
        None => {
            let mut kept = PNG_SIGNATURE.to_vec();
            for index in v["kept"].as_array().unwrap() {
                kept.extend(chunk(&chunks[index.as_u64().unwrap() as usize]));
            }
            format!("={}", to_hex(&kept))
        }
    };
    (input, expected)
}

/// Every shared vector as a cases line the Swift driver reads.
fn cases() -> Vec<String> {
    let path = modules_root().join("packages/clipboard/vectors/sanitize.json");
    let vectors: Json = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut lines = Vec::new();
    for v in vectors["html"].as_array().unwrap() {
        let input = v["input"].as_str().unwrap().as_bytes();
        let output = v["output"].as_str().unwrap().as_bytes();
        let mut line = format!("html {} ={}", to_hex(input), to_hex(output));
        if let Some(plain) = v["plain"].as_str() {
            line.push_str(&format!(" ={}", to_hex(plain.as_bytes())));
        }
        lines.push(line);
    }
    for v in vectors["png"].as_array().unwrap() {
        let (input, expected) = png_case(v);
        lines.push(format!("png {} {expected}", to_hex(&input)));
    }
    lines
}

/// Builds the Rust sanitizer as a static library in this test's own target directory, and
/// returns the archive Cargo reports.
fn rust_static_library() -> PathBuf {
    let target_dir = scratch().join("target");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = run(Command::new(cargo)
        .args(["rustc", "--locked", "--lib", "-p", "exact-pkg-clipboard"])
        .args(["--crate-type", "staticlib", "--target-dir"])
        .arg(&target_dir)
        .arg("--message-format=json-render-diagnostics")
        .env("CARGO_INCREMENTAL", "0"));
    let lib = reported_archive(&String::from_utf8_lossy(&out.stdout), "exact_pkg_clipboard")
        .expect("Cargo reports the exact-pkg-clipboard static library");
    assert!(lib.is_file(), "{} was not built", lib.display());
    lib
}

/// The `.a` file Cargo's messages report for the library target `name`.
fn reported_archive(messages: &str, name: &str) -> Option<PathBuf> {
    messages
        .lines()
        .filter_map(|line| serde_json::from_str::<Json>(line).ok())
        .filter(|row| row["reason"] == "compiler-artifact" && row["target"]["name"] == name)
        .flat_map(|row| row["filenames"].as_array().cloned().unwrap_or_default())
        .filter_map(|file| file.as_str().map(PathBuf::from))
        .find(|file| file.extension().is_some_and(|ext| ext == "a"))
}

/// Emits the `ExactModules` runtime as a static library and module into `out`.
fn runtime_module(out: &Path) -> PathBuf {
    let lib = out.join("libExactModules.a");
    run(Command::new("xcrun")
        .args(["swiftc", "-emit-library", "-static", "-emit-module"])
        .args(["-parse-as-library", "-module-name", "ExactModules"])
        .args(["-swift-version", "6", "-target", MAC_TARGET, "-o"])
        .arg(&lib)
        .arg("-emit-module-path")
        .arg(out.join("ExactModules.swiftmodule"))
        .arg(modules_root().join("apple-runtime/ExactModules.swift")));
    lib
}

/// One adapter, its generated stub, the runtime module, a driver (`tests/<driver>`, built
/// as `main.swift`) and `libraries`, linked into one macOS executable.
struct Driver {
    package: &'static str,
    adapter: &'static str,
    schema: fn() -> exact_module_schema::ModuleSchema,
    driver: &'static str,
}

impl Driver {
    fn build(&self, libraries: &[PathBuf]) -> PathBuf {
        let out = scratch().join(self.package);
        std::fs::create_dir_all(&out).unwrap();
        let runtime = runtime_module(&out);
        let stub = generate_swift6(&(self.schema)(), "core", "ExactModules").unwrap();
        let stub_path = out.join("stub.swift");
        std::fs::write(&stub_path, stub.content).unwrap();
        let main = out.join("main.swift");
        let driver_source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join(self.driver);
        std::fs::copy(driver_source, &main).unwrap();
        let swift = modules_root()
            .join("packages")
            .join(self.package)
            .join("swift");
        let executable = out.join("driver");
        let mut command = Command::new("xcrun");
        command
            .args(["swiftc", "-swift-version", "6", "-target", MAC_TARGET])
            .arg("-I")
            .arg(&out);
        if swift.join("include").is_dir() {
            command.arg("-I").arg(swift.join("include"));
        }
        command
            .arg(&stub_path)
            .arg(swift.join(self.adapter))
            .arg(&main)
            .arg(runtime)
            .args(libraries)
            .arg("-o")
            .arg(&executable);
        run(&mut command);
        executable
    }
}

const CLIPBOARD: Driver = Driver {
    package: "clipboard",
    adapter: "ExactClipboard.swift",
    schema: exact_pkg_clipboard::schema,
    driver: "betapkg_s1_clipboard.swift",
};

const KEYBOARD: Driver = Driver {
    package: "keyboard",
    adapter: "ExactKeyboard.swift",
    schema: exact_pkg_keyboard::schema,
    driver: "betapkg_s1_keyboard.swift",
};

fn run_driver(driver: &Path, lines: &[String], name: &str) -> Output {
    let path = scratch().join(name);
    std::fs::write(&path, lines.join("\n")).unwrap();
    Command::new(driver).arg(&path).output().unwrap()
}

#[test]
#[ignore = "needs xcrun and builds a static library with cargo"]
fn swift_clipboard_seam_answers_every_shared_vector() {
    let driver = CLIPBOARD.build(&[rust_static_library()]);
    let lines = cases();
    assert!(lines.len() >= 43, "only {} vectors", lines.len());
    let out = run_driver(&driver, &lines, "cases.txt");
    let stdout = String::from_utf8_lossy(&out.stdout);
    println!("{stdout}");
    assert!(out.status.success(), "{stdout}");
    assert!(
        stdout.contains(&format!("ran {} mismatches 0", lines.len())),
        "{stdout}"
    );

    // Seed: one expectation the seam does not give (the HTML input passed through
    // unsanitized) is refused by the same run, and only that one.
    let mut seeded = lines.clone();
    let passthrough = seeded[1].split(' ').nth(1).unwrap().to_string();
    seeded[1] = format!("html {passthrough} ={passthrough}");
    let out = run_driver(&driver, &seeded, "seeded.txt");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success(), "{stdout}");
    assert!(
        stdout.contains(&format!("ran {} mismatches 1", seeded.len()))
            && stdout.contains("case 2 (html)"),
        "{stdout}"
    );
}

#[test]
#[ignore = "needs xcrun"]
fn swift_keyboard_overlap_is_the_end_frame_inside_the_window() {
    let driver = KEYBOARD.build(&[]);
    let out = Command::new(&driver).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    println!("{stdout}");
    assert!(out.status.success(), "{stdout}");
    assert!(stdout.contains("ran 6 mismatches 0"), "{stdout}");

    // Seed: the end frame's own height, unclipped, reports the offscreen hide frame as a
    // 336-point keyboard, and is refused by the same run.
    let out = Command::new(&driver)
        .arg("--seed-raw-height")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success(), "{stdout}");
    assert!(
        stdout.contains("offscreen hide frame: answered 336, expected 0")
            && stdout.contains("ran 6 mismatches 4"),
        "{stdout}"
    );
}
