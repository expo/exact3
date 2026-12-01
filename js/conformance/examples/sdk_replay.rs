//! Compare the same paused operations and older images on different targets.
#[path = "../tests/support/replay.rs"]
mod replay;
#[allow(dead_code)]
#[path = "../tests/sdk/runner.rs"]
mod runner;

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    let bundles = std::path::PathBuf::from(
        std::env::var_os("S2_BUNDLES").expect("set S2_BUNDLES to the bundle output directory"),
    );
    let actual = replay::lines(
        |name| std::fs::read_to_string(bundles.join(format!("{name}.mjs"))).unwrap(),
        runner::Schedule::Current,
    );
    print!("{actual}");
    if std::env::args().nth(1).as_deref() != Some("--record") {
        runner::check(&actual, include_str!("sdk-replay.tsv")).unwrap();
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(target_arch = "wasm32")]
fn bundle(name: &str) -> String {
    macro_rules! embedded {
        ($($bundle:literal),+) => {
            match name {
                $($bundle => include_str!(concat!(env!("S2_BUNDLES"), "/", $bundle, ".mjs"))),+,
                _ => panic!("missing embedded bundle {name}"),
            }
        };
    }
    embedded!(
        "zod4", "zod3", "effect", "rpc", "rest", "realtime", "convex", "graphql", "dates",
        "markdown", "count", "bell", "tide"
    )
    .into()
}

/// Exports one UTF-8 string to the example's JavaScript reader. The instance
/// is discarded after the reader copies the returned address and length.
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn sdk_replay() -> u64 {
    let output = replay::lines(bundle, runner::Schedule::Current).leak();
    (u64::from(output.as_ptr() as u32) << 32) | u64::from(output.len() as u32)
}
