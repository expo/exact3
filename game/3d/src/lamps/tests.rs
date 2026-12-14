use super::*;
use exact_game_core::math::Vec3;

#[cfg(debug_assertions)]
fn assets() -> crate::ModelAssets {
    crate::ModelAssets::new(
        exact_game_asset::Shelf::default(),
        &exact_game_asset::catalogue::write(256, [0; 2], &[], &[]),
    )
    .unwrap()
}

#[cfg(debug_assertions)]
#[test]
fn lamps_before_sockets_are_refused() {
    let mut solids = Solids::new();
    solids.lamps();
    assert_eq!(
        solids.socket_models(assets(), 1, 1).err(),
        Some("A-socket-lamps-order: call socket_models(...), then socket_lamps()")
    );
}

#[cfg(debug_assertions)]
#[test]
fn ordinary_lamps_on_sockets_are_refused_before_installing_hooks() {
    let (mut solids, _) = Solids::new().socket_models(assets(), 1, 1).unwrap();
    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| solids.lamps()));
    assert!(solids.lamps.is_none());
    let refused = refused.expect_err("ordinary lamps must refuse sockets");
    let message = refused
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| refused.downcast_ref::<String>().map(String::as_str))
        .unwrap();
    assert_eq!(message, "A-socket-lamps: use socket_lamps()");
}

#[cfg(debug_assertions)]
#[test]
fn ordinary_lamps_install_only_the_ordinary_table() {
    assert!(HOOKS.socket_frame.is_none());
    let mut rigid = Solids::new();
    rigid.lamps();
    assert!(std::ptr::eq(rigid.lamps.unwrap().1, &HOOKS));
    for lamps_first in [false, true] {
        let mut solids = Solids::new();
        if lamps_first {
            solids.lamps();
        }
        let (mut solids, _) = solids.animated_models(assets(), 1, 1).unwrap();
        if !lamps_first {
            solids.lamps();
        }
        assert!(std::ptr::eq(solids.lamps.unwrap().1, &HOOKS));
    }
}

#[cfg(debug_assertions)]
#[test]
fn socket_lamps_require_sockets_before_installing_hooks() {
    let (mut solids, _) = Solids::new().animated_models(assets(), 1, 1).unwrap();
    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| solids.socket_lamps()));
    assert!(solids.lamps.is_none());
    let refused = refused.expect_err("socket lamps must require sockets");
    let message = refused
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| refused.downcast_ref::<String>().map(String::as_str))
        .unwrap();
    assert_eq!(
        message,
        "A-socket-lamps-missing: call socket_models(...), then socket_lamps()"
    );
}

#[cfg(debug_assertions)]
#[test]
fn socket_lamps_install_only_the_socket_table() {
    let (mut solids, _) = Solids::new().socket_models(assets(), 1, 1).unwrap();
    assert!(solids.lamps.is_none());
    solids.socket_lamps();
    let hooks = solids.lamps.unwrap().1;
    assert!(hooks.socket_frame.is_some());
    assert!(!std::ptr::eq(hooks, &HOOKS));
    assert!(!std::ptr::fn_addr_eq(hooks.frame, HOOKS.frame));
}

#[test]
fn point_sample_includes_range_incidence_and_distance_floor() {
    let lamp = Lamp::new([1., 0.5, 0.], 16., 4.);
    let offset = Vec3::Z * 2.;
    // Quarter intensity at two metres, half incidence, (1 - 1/16)^2 range window.
    let normal = Vec3::new(0.8660254, 0., -0.5);
    assert_eq!(
        lamp.illuminance(offset, normal),
        [1.7578125, 0.87890625, 0.]
    );
    assert_eq!(lamp.illuminance(offset, -normal), [0.; 3]);
    assert_eq!(lamp.illuminance(Vec3::ZERO, -Vec3::Z), [0.; 3]);
    assert_eq!(lamp.illuminance(offset * 2., -Vec3::Z), [0.; 3]);
    assert_eq!(lamp.illuminance(offset * 3., -Vec3::Z), [0.; 3]);
    let disabled = Lamp { range: 0., ..lamp };
    assert_eq!(disabled.illuminance(offset, normal), [0.; 3]);
    assert_eq!(lamp.illuminance(Vec3::Z * 0.001, -Vec3::Z)[0], 160_000.);
}

#[test]
fn spot_interpolates_in_cosines_and_emits_only_forward() {
    let spot = Spot::new([1.; 3], 1., 10., 0., core::f32::consts::FRAC_PI_3);
    let offset = Vec3::X;
    let full = spot.lamp.illuminance(offset, -offset);
    assert_eq!(spot.illuminance(offset, offset, -offset), full);
    assert_eq!(spot.illuminance(offset, -offset, -offset), [0.; 3]);
    assert_eq!(spot.illuminance(Vec3::ZERO, offset, -offset), [0.; 3]);
    // cos(theta) = 0.625 is one quarter from the outer cone to the axis.
    let axis = Vec3::new(0.625, 0.78062475, 0.);
    let sample = spot.illuminance(offset, axis, -offset);
    for (lit, centre) in sample.into_iter().zip(full) {
        assert!((lit - centre * 0.15625).abs() < 0.000002);
    }
    let needle = Spot {
        outer: 0.00001,
        ..spot
    };
    assert_eq!(needle.illuminance(offset, offset, -offset), full);
    assert_eq!(needle.illuminance(offset, axis, -offset), [0.; 3]);
}

#[test]
fn spot_keeps_full_intensity_inside_the_inner_cone_at_close_range() {
    use core::f32::consts::{FRAC_PI_2, FRAC_PI_3};
    let spot = Spot::new([1., 0.5, 0.25], 2., 4., FRAC_PI_3, FRAC_PI_2);
    let offset = -Vec3::Y * 0.001;
    let axis = Vec3::new(0.6, -0.8, 0.);
    assert_eq!(
        spot.illuminance(offset, axis, Vec3::Y),
        [20_000., 10_000., 5_000.]
    );
    assert_eq!(spot.illuminance(offset, axis, -Vec3::Y), [0.; 3]);
    assert_eq!(spot.illuminance(offset, Vec3::X, Vec3::Y), [0.; 3]);
}
