//! Normal-build golden `Selection` parity check across all nine game render and
//! environment crates (`LLP 1233.000` D1.4 & D1.6).
//!
//! Shares `game/render-core/tests/support/selections.rs` and
//! `game/render-core/tests/golden_selections.txt` with the linked no-`wgpu`
//! `--release --cfg exact_baked_shaders` probe in `game/render-core/tests/baked_warnings.rs`.

#[path = "../../../render-core/tests/support/selections.rs"]
mod shared_selections;

use exact_game_render_core::Selection;

const GOLDEN: &str = include_str!("../../../render-core/tests/golden_selections.txt");
const ARM_HEX: &str = include_str!("../../../3d/tests/arm.hex");

fn compare_against_golden(actual: &[(String, Selection)], golden: &str) -> Result<(), String> {
    let rendered = shared_selections::format_golden_selections(actual);
    if rendered == golden {
        Ok(())
    } else {
        Err(format!(
            "selection table drifted from golden_selections.txt\n--- expected ---\n{golden}\n--- actual ---\n{rendered}"
        ))
    }
}

#[test]
fn normal_build_selections_match_golden_table() {
    let rows = shared_selections::collect_golden_selections(ARM_HEX);
    assert!(
        rows.len() >= 12,
        "expected >= 12 production selection rows across all nine crates, got {}",
        rows.len()
    );
    if std::env::var_os("EXACT_UPDATE_GOLDEN_SELECTIONS").is_some() {
        let rendered = shared_selections::format_golden_selections(&rows);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../render-core/tests/golden_selections.txt");
        std::fs::write(&path, rendered).expect("write golden_selections.txt");
        return;
    }
    compare_against_golden(&rows, GOLDEN).expect("normal build selections must match golden table");
}

/// W1 seed: altering a parameter or version word in any producer's Selection must be refused.
#[test]
fn seeded_parameter_or_version_word_mismatch_is_refused() {
    let mut rows = shared_selections::collect_golden_selections(ARM_HEX);
    assert!(
        compare_against_golden(&rows, GOLDEN).is_ok(),
        "unmutated selections must match golden"
    );
    let terrain_idx = rows
        .iter()
        .position(|(_, sel)| sel.name == "procedural-terrain")
        .expect("procedural-terrain row present");
    rows[terrain_idx].1.words[0] ^= 1;
    let err = compare_against_golden(&rows, GOLDEN)
        .expect_err("mutated parameter/version word must be refused");
    assert!(err.contains("procedural-terrain"), "{err}");
}
