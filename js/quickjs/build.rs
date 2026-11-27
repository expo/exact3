#[cfg(feature = "scoreboard")]
#[path = "build/fixtures.rs"]
mod fixtures;
use std::path::Path;

fn main() {
    let vendor = Path::new("../../vendor/quickjs-ng");
    println!("cargo:rerun-if-changed={}", vendor.display());
    for source in ["native.c", "bridge.c", "allocator.c", "checkpoint.c"] {
        println!("cargo:rerun-if-changed=src/{source}");
    }
    let mut build = cc::Build::new();
    build
        .include(vendor)
        .define("_GNU_SOURCE", None)
        .flag_if_supported("-std=gnu11")
        .warnings(false);
    for file in [
        "quickjs.c",
        "libregexp.c",
        "libunicode.c",
        "xsum.c",
        "cutils.c",
    ] {
        build.file(vendor.join(file));
    }
    build.file("src/native.c");
    #[cfg(feature = "scoreboard")]
    if cfg!(feature = "small-runtime") {
        // The build compiler always understands source, even when the runtime
        // archive deliberately omits it.
        let mut bake = build.clone();
        bake.cargo_metadata(false).compile("exact_quickjs_bake");
        fixtures::generate(&bake, "libexact_quickjs_bake.a");
    }
    // --all-features keeps the suite's complete ECMAScript runtime.
    let reduced = cfg!(feature = "small-runtime") && !cfg!(feature = "test262");
    if reduced {
        build
            .define("EXACT_SMALL_RUNTIME", None)
            .define("QJS_DISABLE_PARSER", None);
    }
    if cfg!(feature = "test262") {
        println!("cargo:rerun-if-changed=src/test262.c");
        build.define("EXACT_TEST262", None);
    }
    build.compile("exact_quickjs");
    #[cfg(feature = "scoreboard")]
    if !cfg!(feature = "small-runtime") {
        fixtures::generate(&build, "libexact_quickjs.a");
    }
    if std::env::var("CARGO_CFG_TARGET_FAMILY").as_deref() == Ok("unix") {
        println!("cargo:rustc-link-lib=m");
    }
}
