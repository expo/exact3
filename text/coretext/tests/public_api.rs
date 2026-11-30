//! Every Apple name this package uses is declared in the SDK's public
//! headers: the functions, constants and keys of `src/ffi/sys.rs`, and the
//! classes, selectors and functions the TextKit reader of the tests sends.
#![cfg(target_os = "macos")]
use std::{fs, path::Path};

fn headers() -> String {
    let sdk = std::process::Command::new("xcrun")
        .args(["--sdk", "macosx", "--show-sdk-path"])
        .output()
        .expect("xcrun");
    assert!(
        sdk.status.success(),
        "no macOS SDK; fix: install Xcode's command line tools"
    );
    let sdk = String::from_utf8(sdk.stdout).unwrap();
    let sdk = Path::new(sdk.trim());
    let mut text = String::new();
    let mut read = |dir: std::path::PathBuf| {
        for entry in fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|x| x == "h") {
                text.push_str(&String::from_utf8_lossy(&fs::read(&path).unwrap()));
            }
        }
    };
    for framework in [
        "CoreText",
        "CoreFoundation",
        "CoreGraphics",
        "AppKit",
        "Foundation",
    ] {
        read(sdk.join(format!(
            "System/Library/Frameworks/{framework}.framework/Headers"
        )));
    }
    read(sdk.join("usr/include/objc"));
    read(sdk.join("usr/include/malloc"));
    text
}

/// Whether `name` stands in `headers` as a whole identifier.
fn declared(headers: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    headers.match_indices(name).any(|(at, _)| {
        !headers[..at].ends_with(word) && !headers[at + name.len()..].starts_with(word)
    })
}

/// The identifiers after each `marker` in `source`.
fn after<'a>(source: &'a str, marker: &str) -> Vec<&'a str> {
    source
        .match_indices(marker)
        .map(|(at, _)| {
            let rest = &source[at + marker.len()..];
            &rest[..rest
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap()]
        })
        .collect()
}

fn undeclared(source: &str, headers: &str) -> Vec<String> {
    let mut names = vec![];
    for marker in ["pub fn ", "pub static ", "pub const ", "    fn "] {
        names.extend(after(source, marker));
    }
    names.retain(|name| {
        name.starts_with(|c: char| c.is_uppercase())
            || name.starts_with('k')
            || name.starts_with("objc_")
            || name.starts_with("sel_")
    });
    // A class or a selector sent through the runtime is a string literal:
    // a class by its name, a selector by each of its keywords, a setter by
    // the property it sets.
    let sends = source.contains("objc_msgSend");
    for literal in source.split('"').skip(1).step_by(2).filter(|_| sends) {
        let literal = literal.trim_end_matches("\\0");
        let selector = literal.contains(':') || literal.starts_with(char::is_lowercase);
        let plain = |c: char| c.is_alphanumeric() || c == ':';
        if literal.starts_with("NS") && literal.chars().all(char::is_alphanumeric) {
            names.push(literal);
        } else if selector && !literal.is_empty() && literal.chars().all(plain) {
            names.extend(literal.split(':').filter(|keyword| !keyword.is_empty()));
        }
    }
    let property = |name: &str| {
        name.strip_prefix("set").map(|rest| {
            let mut chars = rest.chars();
            let first = chars.next().map(|c| c.to_ascii_lowercase());
            first.into_iter().chain(chars).collect::<String>()
        })
    };
    names
        .into_iter()
        .filter(|name| {
            !declared(headers, name)
                && !property(name).is_some_and(|property| declared(headers, &property))
        })
        .map(str::to_string)
        .collect()
}

/// The package's source files, tests included.
fn sources(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|x| x == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn every_apple_name_is_declared_in_the_sdk_headers() {
    let headers = headers();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![];
    sources(&root.join("src"), &mut files);
    sources(&root.join("tests"), &mut files);
    // Every file that declares a foreign function or sends a message.
    let mut foreign = vec![];
    for file in files.iter().filter(|file| !file.ends_with("public_api.rs")) {
        let source = fs::read_to_string(file).unwrap();
        if source.contains("extern \"C\"") {
            assert_eq!(
                undeclared(&source, &headers),
                Vec::<String>::new(),
                "{file:?}"
            );
            foreign.push(file.file_name().unwrap().to_str().unwrap().to_string());
        }
    }
    foreign.sort();
    assert_eq!(foreign, ["cost.rs", "spike.rs", "sys.rs", "textkit.rs"]);
    let ffi = fs::read_to_string(root.join("src/ffi/sys.rs")).unwrap();
    assert!(after(&ffi, "pub fn ").len() > 40);
}

#[test]
fn seeded_an_undeclared_name_is_refused() {
    let headers = headers();
    let source = "extern \"C\" {\n    fn objc_msgSend();\n    pub fn CTTypesetterCreateLine(a: usize);\n    \
                  pub fn CTTypesetterBreakLikeTheBrowser(a: usize);\n}\n\
                  send!(Id; object, \"setLineFragmentPadding:\");\n\
                  send!(Id; object, \"setHiddenBreakMode:\");";
    assert_eq!(
        undeclared(source, &headers),
        ["CTTypesetterBreakLikeTheBrowser", "setHiddenBreakMode"]
    );
}
