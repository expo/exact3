//! Showstopper I (LLP 1208.005): pay-for-what-you-use atmospheric sky,
//! volumetric height fog & sun shafts, screen-space Radiance Cascades GI,
//! and AgX filmic tone mapping for linear HDR views.

#![forbid(unsafe_code)]

mod agx;
mod fog;
mod radiance;

pub use agx::{agx_list, AgxToneMap};
pub use fog::{atmosphere_fog_list, AtmosphericFog};
pub use radiance::{radiance_cascades_list, RadianceCascades};

/// Combined registration list for [`AgxToneMap`], [`AtmosphericFog`], and [`RadianceCascades`].
pub fn list() -> &'static exact_game_core::List {
    const LIST_NAME: &str = concat!(env!("CARGO_PKG_NAME"), "::", module_path!());
    static LIST: exact_game_core::List = exact_game_core::List {
        id: exact_game_core::ListId(exact_game_core::data::fnv1a(LIST_NAME.as_bytes())),
        name: exact_game_core::data::shown(LIST_NAME),
        #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
        path: module_path!(),
        columns: &[],
        looks: &[
            exact_game_core::LookEntry {
                id: <AgxToneMap as exact_game_core::Component>::ID,
                name: exact_game_core::data::shown("AgxToneMap"),
            },
            exact_game_core::LookEntry {
                id: <AtmosphericFog as exact_game_core::Component>::ID,
                name: exact_game_core::data::shown("AtmosphericFog"),
            },
            exact_game_core::LookEntry {
                id: <RadianceCascades as exact_game_core::Component>::ID,
                name: exact_game_core::data::shown("RadianceCascades"),
            },
        ],
        resources: &[],
        cues: &[],
        deadlines: None,
    };
    &LIST
}
