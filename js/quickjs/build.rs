#[cfg(feature = "scoreboard")]
#[path = "build/fixtures.rs"]
mod fixtures;
use std::path::Path;

fn main() {
    let vendor = Path::new("../../vendor/quickjs-ng");
    println!("cargo:rerun-if-changed={}", vendor.display());
    println!("cargo:rerun-if-changed=src/native.c");
    let mut build = cc::Build::new();
    build
        .include(vendor)
        .define("_GNU_SOURCE", None)
        .std("gnu11")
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
    build.file("src/native.c").compile("exact_quickjs");
    #[cfg(feature = "scoreboard")]
    fixtures::generate(&build);
    if std::env::var("CARGO_CFG_TARGET_FAMILY").as_deref() == Ok("unix") {
        println!("cargo:rustc-link-lib=m");
    }
}
