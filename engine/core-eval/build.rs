use std::{env, fs, path::PathBuf};

const HEADER: &str = r#"#[allow(unused_imports)]
use crate::prelude::*;
#[cfg(not(feature = "std"))]
#[allow(unused_imports)]
use crate::FloatExt as _;
#[cfg(not(feature = "std"))]
#[allow(dead_code, unused_imports)]
mod std {
    pub use core::{cmp, iter, mem, str};
}
"#;

fn wrap(source: &str) -> String {
    let mut out = String::with_capacity(source.len() + HEADER.len() + 16);
    out.push_str(HEADER);
    for line in source.lines() {
        if let Some(rest) = line.strip_prefix("//!") {
            out.push_str("//");
            out.push_str(rest);
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

fn main() {
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("../api/src/host_seams");

    for (rel, dst) in [
        ("lists.rs", "runner_lists.rs"),
        ("strings.rs", "runner_strings.rs"),
    ] {
        let path = root.join(rel);
        println!("cargo:rerun-if-changed={}", path.display());
        let src = fs::read_to_string(&path).expect("read runner source");
        fs::write(out_dir.join(dst), wrap(&src)).expect("write wrapped runner source");
    }

    let format_mod = root.join("format/mod.rs");
    let format_locale = root.join("format/locale.rs");
    println!("cargo:rerun-if-changed={}", format_mod.display());
    println!("cargo:rerun-if-changed={}", format_locale.display());
    let mod_src = fs::read_to_string(&format_mod).expect("read runner format/mod.rs");
    let locale_src = fs::read_to_string(&format_locale).expect("read runner format/locale.rs");
    let inline_locale = format!("mod locale {{\n{}}}\n", wrap(&locale_src));
    let combined = wrap(&mod_src).replace("mod locale;\n", &inline_locale);
    fs::write(out_dir.join("runner_format.rs"), combined).expect("write runner_format.rs");
}
