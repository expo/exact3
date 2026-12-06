//! The flat start's executable has no account or projected envelope reader.
#![cfg(unix)]

#[allow(dead_code)]
#[path = "start/support.rs"]
mod support;

use exact_engine_origin::CollectionLinks;

#[test]
fn a_flat_origin_links_only_its_envelope_reader() {
    let (_temp, path) = support::directory();
    let refused = exact_origin_start::start(
        CollectionLinks::FLAT,
        std::hint::black_box(b"no envelope"),
        path,
        || {
            exact_store_file_host::NativeDirectory::new(
                exact_store_file_host::collection_partition("test.exact.flat", "notes"),
                Default::default(),
            )
        },
        exact_engine_origin::descriptor,
        support::BOUND,
        || {},
        support::open,
    );
    assert!(matches!(
        refused.err().unwrap().why,
        exact_origin_start::Why::Envelope(_)
    ));

    let output = std::process::Command::new("nm")
        .arg("-p")
        .arg(std::env::current_exe().unwrap())
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    let symbols = String::from_utf8(output.stdout).unwrap();
    // Rust mangling prefixes identifiers with their length. Read those names
    // directly so the probe needn't demangle the executable's generic symbols.
    let linked = |owner: &str, name: &str| {
        let name = format!("{}{name}", name.len());
        symbols
            .lines()
            .any(|line| line.contains(&name) && line.contains(owner))
    };
    assert!(linked("14CollectionPlan", "decode_flat"));
    for (owner, unexpected) in [
        ("14CollectionPlan", "decode"),
        ("14CollectionPlan", "decode_account"),
        ("14CollectionPlan", "decode_with_account"),
        ("14CollectionPlan", "decode_extended"),
        ("7account", "account_parts"),
        ("11Declaration", "projected_order"),
        ("11OriginOrder", "read_fields"),
        ("19ProjectedOrderLinks", "PROJECTED"),
        ("", "projected_window_fits"),
        ("", "apply_projected"),
    ] {
        assert!(!linked(owner, unexpected), "flat start linked {unexpected}");
    }
}
