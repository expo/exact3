//! The schema of the fixture page.
use exact_game_wharf::{Args, WharfGame};
type Drift = WharfGame;
mod exact_game_drift {
    pub const SEED: u64 = 1;
}
include!("../../../web/fixture/examples/schema/body.rs");
