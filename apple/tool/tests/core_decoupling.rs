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
fn schema_text_and_helpers_match_exact_kernel_parity() {
    // 1. FontVariations / FontFeatures CSS serialization parity (extracted into exact_schema::text).
    let s_var =
        exact_schema::text::FontVariations::from_axes(&[(u32::from_be_bytes(*b"wght"), 650.0)]);
    let k_var =
        exact_kernel::style::FontVariations::from_axes(&[(u32::from_be_bytes(*b"wght"), 650.0)]);
    assert_eq!(s_var.css(), k_var.css());
    assert_eq!(
        exact_schema::text::FontFeatures::default().css(),
        exact_kernel::style::FontFeatures::default().css()
    );

    // 2. Confirmation alert rules parity.
    for texts in 0..=3 {
        for actions in 0..=4 {
            for cancels in 0..=2 {
                assert_eq!(
                    exact_schema::confirmation::is_alert(texts, actions, cancels),
                    exact_kernel::confirmation::is_alert(texts, actions, cancels)
                );
            }
        }
    }
    let lines = vec!["First line".to_owned(), "Second line".to_owned()];
    assert_eq!(
        exact_schema::confirmation::alert_text(Some("Title"), &lines),
        exact_kernel::confirmation::alert_text(Some("Title"), &lines)
    );
    assert_eq!(
        exact_schema::confirmation::alert_text(None, &lines),
        exact_kernel::confirmation::alert_text(None, &lines)
    );

    // 3. Paint order & button policy parity.
    for style in ["plain", "bordered", "gray", "glass", "tinted-glass"] {
        for disabled in [false, true] {
            assert_eq!(
                exact_schema::paint_order::button_policy(style, disabled),
                exact_kernel::paint_order::button_policy(style, disabled)
            );
        }
    }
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
    assert_eq!(
        exact_schema::paint_order::decide(&[(own_a, Default::default()), (own_b, pot_b)]),
        exact_kernel::paint_order::decide(&[(own_a, Default::default()), (own_b, pot_b)])
    );
    assert_eq!(
        exact_schema::paint_order::rank(&own_a, false),
        exact_kernel::paint_order::rank(&own_a, false)
    );

    // 4. Bar facts parity.
    for asked_none in [false, true] {
        for header in [false, true] {
            for pushed in [false, true] {
                for back_button in [false, true] {
                    assert_eq!(
                        exact_schema::bars::Bar::of(asked_none, header, pushed, back_button),
                        exact_kernel::bars::Bar::of(asked_none, header, pushed, back_button)
                    );
                }
            }
        }
    }
}
