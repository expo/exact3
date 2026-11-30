use exact_game_core::{data, math::Vec3, Data};

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Level {
    pub seed: u64,
    /// X and Z locate a ray. Y is the clearance above the hit.
    pub lanterns: [Vec3; 3],
    pub sweep: Vec3,
    pub cargo: Vec3,
    pub sign: data::Str<64>,
}

exact_game_core::authored! { pub Authored { params: [], tables: [Level], looks: [] } }
