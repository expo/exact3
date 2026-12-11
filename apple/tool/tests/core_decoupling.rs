//! Automated target-graph and differential parity tests for `LLP 1237.000` (decoupling
//! `std` Core Apple products from `exact-kernel` and `taffy`).

use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn host_target_triple() -> String {
    let out = Command::new("rustc")
        .arg("-vV")
        .output()
        .expect("rustc -vV");
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .find_map(|line| line.strip_prefix("host: "))
        .expect("host triple in rustc -vV")
        .trim()
        .to_owned()
}

#[test]
fn std_core_product_target_graph_has_zero_kernel_or_taffy() {
    let root = repo_root();
    let triple = host_target_triple();
    for (label, rustflags) in [
        ("minimal-std-core", "--cfg exact_core_product"),
        (
            "full-5-flag-std-core",
            "--cfg exact_core_product --cfg exact_typography --cfg exact_canvas_images --cfg exact_scene_colours --cfg exact_native",
        ),
    ] {
        let out = Command::new("cargo")
            .current_dir(&root)
            .env("RUSTFLAGS", rustflags)
            .args([
                "tree",
                "--offline",
                "-p",
                "exact-apple-session",
                "-e",
                "normal",
                "--target",
                &triple,
            ])
            .output()
            .expect("cargo tree");
        assert!(
            out.status.success(),
            "cargo tree failed for {label}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let graph = String::from_utf8_lossy(&out.stdout);
        for forbidden in ["exact-kernel ", "taffy ", "exact-runner "] {
            assert!(
                !graph.contains(forbidden),
                "{label} target graph unexpectedly depends on `{}`:\n{graph}",
                forbidden.trim()
            );
        }
        assert!(
            graph.contains("exact-core-engine "),
            "{label} target graph must still include exact-core-engine"
        );
        assert!(
            graph.contains("exact-schema "),
            "{label} target graph must include exact-schema"
        );
    }
}

#[test]
fn schema_text_and_helpers_match_exact_kernel_style_and_invariants() {
    let s_var =
        exact_schema::text::FontVariations::from_axes(&[(u32::from_be_bytes(*b"wght"), 650.0)]);
    let k_var = exact_kernel_style::style::FontVariations::from_axes(&[(
        u32::from_be_bytes(*b"wght"),
        650.0,
    )]);
    assert_eq!(s_var.css(), k_var.css());
    assert_eq!(
        exact_schema::text::FontFeatures::default().css(),
        exact_kernel_style::style::FontFeatures::default().css()
    );

    // Confirmation alert rules.
    assert!(exact_schema::confirmation::is_alert(1, 2, 1));
    assert!(!exact_schema::confirmation::is_alert(0, 2, 1));
    assert!(!exact_schema::confirmation::is_alert(1, 3, 1));
    let lines = vec!["First line".to_owned(), "Second line".to_owned()];
    assert_eq!(
        exact_schema::confirmation::alert_text(Some("Title"), &lines),
        (
            Some("Title".to_owned()),
            Some("First line\nSecond line".to_owned())
        )
    );
    assert_eq!(
        exact_schema::confirmation::alert_text(None, &lines),
        (
            Some("First line".to_owned()),
            Some("Second line".to_owned())
        )
    );

    // Paint order & button policy.
    assert!(exact_schema::paint_order::button_policy("glass", false));
    assert!(!exact_schema::paint_order::button_policy("plain", false));
    let own_a = exact_schema::paint_order::Own {
        positioned: true,
        stacks: false,
        z: Some(5),
        policy: false,
        outside: false,
    };
    let own_b = exact_schema::paint_order::Own {
        positioned: false,
        stacks: false,
        z: None,
        policy: false,
        outside: false,
    };
    let pot_b = exact_schema::paint_order::Potentials {
        z: false,
        level0: true,
    };
    let decided = exact_schema::paint_order::decide(&[(own_a, Default::default()), (own_b, pot_b)]);
    assert_eq!(decided.len(), 2);
    assert_eq!(exact_schema::paint_order::rank(&own_a, false), 10);

    // Bar facts.
    assert_eq!(
        exact_schema::bars::Bar::of(true, false, false, false),
        exact_schema::bars::Bar::Hidden
    );
    assert_eq!(
        exact_schema::bars::Bar::of(false, true, false, false),
        exact_schema::bars::Bar::Header
    );
    assert_eq!(
        exact_schema::bars::Bar::of(false, false, true, true),
        exact_schema::bars::Bar::Back
    );
}
