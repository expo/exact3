//! The swept traces pin the order and contents of every response when the
//! publication seed includes supporting contacts alongside strikes (LLP 1188 D7).
#[path = "../architecture/added_shapes.rs"]
mod added_shapes;
#[path = "../common/mod.rs"]
mod common;
#[path = "../architecture/swept.rs"]
mod swept;
#[path = "../../../core/tests/shared/trace_query.rs"]
mod trace_query;
use exact_game_core::World;

fn every_response(w: &mut World) {
    w.capability_mut::<crate::Physics3D>().state.2.ccd.fault =
        crate::support_tests::SupportFault::EveryResponse;
}

#[test]
#[ignore = "hourly: the pinned traces with every response published"]
fn every_swept_response_has_a_distinct_publication_trace() {
    let digests = [
        swept::digest_armed(every_response),
        added_shapes::prism_armed(every_response),
        added_shapes::point_hull_armed(every_response),
    ];
    println!("all responses: {digests:#018x?}");
    assert_eq!(
        digests,
        [0x4ca3a9d56ee4d205, 0x7a88b3c0ff10fc83, 0xeb0f3131645130bd]
    );
}

/// The earlier saves, loaded and stepped twenty ticks: a digest of every
/// body's pose and velocity bits after each tick, with the support-plane cap
/// on a clipped pair and with the cap off.
fn earlier_motion(cap: bool) -> [u64; 4] {
    use exact_game_core::{Game, Input, Registration, Sim, Transform};
    struct Observed;
    impl Game for Observed {
        type Args = ();
        fn registration() -> Registration {
            crate::register(Registration::new())
        }
        fn setup(w: &mut World, _: &()) {
            crate::initialize(w, Some(common::limits()));
        }
        fn tick(w: &mut World, _: &Input, _: &()) {
            let _ = crate::step(w);
        }
    }
    let saves = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/main-saves");
    [
        "generated-119",
        "generated-122",
        "generated-147",
        "generated-408",
    ]
    .map(|name| {
        let text = std::fs::read_to_string(saves.join(format!("{name}.save.hex"))).unwrap();
        let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
        let bytes: Vec<u8> = digits
            .chunks(2)
            .map(|d| u8::from_str_radix(std::str::from_utf8(d).unwrap(), 16).unwrap())
            .collect();
        let mut sim = Sim::load::<Observed>(&bytes).unwrap();
        sim.edit(|w| {
            w.capability_mut::<crate::Physics3D>()
                .state
                .2
                .ccd
                .geometry
                .clipped_gap_seed = !cap
        });
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for _ in 0..20 {
            sim.step(1);
            let w = sim.world();
            let mut rows: Vec<_> = w
                .query::<(&Transform, &crate::Velocity3D)>()
                .iter()
                .map(|(e, (t, v))| {
                    let (p, q) = (t.0.translation, t.0.rotation);
                    let mut row = vec![p.x, p.y, p.z, q.x, q.y, q.z, q.w];
                    row.extend(v.linear.iter().chain(&v.angular));
                    (e.index, row)
                })
                .collect();
            rows.sort_by_key(|r| r.0);
            for x in rows.iter().flat_map(|r| &r.1) {
                h = (h ^ u64::from(x.to_bits())).wrapping_mul(0x0100_0000_01b3);
            }
        }
        h
    })
}

/// The saved roots and velocities agree under either clipped-gap diagnostic.
#[test]
fn saved_motion_agrees_under_both_clipped_gap_rules() {
    let capped = earlier_motion(true);
    assert_eq!(capped, earlier_motion(false));
    assert_eq!(
        capped,
        [
            0xcdcb_24bb_d52e_81ab,
            0xb8e8_2d1d_6484_9e83,
            0xb0e4_101b_da90_3645,
            0x540e_75d2_027d_8ced,
        ]
    );
}
