//! A game's Vulkan bundle, baked through `exact-game-bake` from its producers
//! and target-matched renderer with eager pipeline materialization (LLP 1183.014 N11,
//! LLP 1225.000 D2/D3).

use exact_android_shell::{Insets, RawViewFacts};
use exact_game_android::Registered;
use exact_game_bake::{
    bake_spec, expected_table, verify_bundle, BakeReport, BakeSpec, RendererKind, TargetKind,
    VerifyReport,
};
use exact_game_render_core::ShaderKeys;

pub const PERIOD: u64 = 16_666_667;

/// The view every run opens: half Drift's window, whose movers it shows.
pub const WIDTH: u32 = 272;
pub const HEIGHT: u32 = 272;

/// A game under test: its registration and unified shader bake specification.
pub struct Game {
    pub registered: Registered,
    pub spec: fn() -> BakeSpec,
    pub table: fn() -> ShaderKeys,
}

fn view_facts() -> exact_game_host::ViewFacts {
    exact_game_android::host_facts(raw(WIDTH, HEIGHT).derive().unwrap())
}

pub fn drift_spec() -> BakeSpec {
    BakeSpec {
        name: "drift",
        renderer: RendererKind::Standard,
        producers: exact_game_drift::interactive::producers,
        make_world: |caps, eager| {
            exact_game_drift::hosted_with_bundle_for(
                exact_game_drift::Args::default(),
                None,
                caps,
                eager,
            )
        },
        view: view_facts(),
        frames: 8,
        period_ns: PERIOD,
        probes: &[],
        compute_shaders: None,
        render_shaders: None,
    }
}

pub fn greybox_spec() -> BakeSpec {
    BakeSpec {
        name: "greybox",
        renderer: RendererKind::ForPost,
        producers: exact_game_greybox::host::producers,
        make_world: |caps, eager| {
            exact_game_greybox::hosted_with_bundle_for(
                exact_game_greybox::Args::default(),
                None,
                caps,
                eager,
            )
        },
        view: view_facts(),
        frames: 8,
        period_ns: PERIOD,
        probes: &[],
        compute_shaders: None,
        render_shaders: None,
    }
}

pub fn drift() -> Game {
    Game {
        registered: Registered {
            name: "drift",
            hosted: exact_game_drift::hosted_from_args,
            bundle_sha256: None,
            hosted_with_assets: None,
        },
        spec: drift_spec,
        table: || expected_table(&drift_spec(), TargetKind::Vulkan).expect("drift shader table"),
    }
}

pub fn greybox() -> Game {
    Game {
        registered: Registered {
            name: "greybox",
            hosted: exact_game_greybox::hosted_from_args,
            bundle_sha256: None,
            hosted_with_assets: None,
        },
        spec: greybox_spec,
        table: || {
            expected_table(&greybox_spec(), TargetKind::Vulkan).expect("greybox shader table")
        },
    }
}

/// A view of these pixels at density 1.
pub fn raw(width_px: u32, height_px: u32) -> RawViewFacts {
    RawViewFacts {
        width_px,
        height_px,
        density: 1.0,
        status: Insets([0; 4]),
        navigation: Insets([0; 4]),
        caption: Insets([0; 4]),
        cutout: Insets([0; 4]),
    }
}

/// Bake one game's Vulkan bundle and report through `exact-game-bake`.
pub fn bake_report(game: &Game) -> Result<BakeReport, String> {
    bake_spec(&(game.spec)(), TargetKind::Vulkan)
}

/// The game's complete `EXGSKEY1` + Vulkan manifest bundle.
pub fn bundle(game: &Game) -> Vec<u8> {
    bake_report(game)
        .expect("bake Vulkan shader bundle; fix: run under gpu/scripts/vulkan-environment.mjs")
        .bundle
}

/// Verify one game's Vulkan bundle via `exact-game-bake` (strict `ShaderKeys::decode`,
/// source-derived selection table + layout closure, and pinned `spirv-val`).
pub fn verify_game_bundle(game: &Game, bytes: &[u8]) -> Result<VerifyReport, String> {
    verify_bundle(&(game.spec)(), bytes, TargetKind::Vulkan)
}
