//! Bitwise acceptance of square root and normalization, including invalid lengths.

use exact_game_math::{sqrt, Quat, Vec2, Vec3};

const EDGES: [u32; 18] = [
    0,
    0x8000_0000,
    1,
    0x8000_0001,
    0x007f_ffff,
    0x0080_0000,
    0x3f7f_ffff,
    0x3f80_0000,
    0x3f80_0001,
    0x4000_0000,
    0x7f7f_ffff,
    0xff7f_ffff,
    0x7f80_0000,
    0xff80_0000,
    0x7fc0_0000,
    0xffc0_0001,
    0x7f80_0001,
    0xff80_0001,
];

fn next(seed: &mut u32) -> u32 {
    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    *seed
}

fn same_sqrt(bits: u32, operation: impl Fn(f32) -> f32) -> bool {
    let x = f32::from_bits(bits);
    let (got, want) = (operation(x), libm::sqrtf(x));
    got.to_bits() == want.to_bits() || (got.is_nan() && want.is_nan())
}

#[test]
fn sqrt_edges_and_seeded_million() {
    let mut seed = 0x7193_2ac5;
    for bits in EDGES
        .into_iter()
        .chain((0..1_000_000).map(|_| next(&mut seed)))
    {
        assert!(same_sqrt(bits, sqrt), "sqrt differs at {bits:08x}");
    }
    for root in [sqrt as fn(f32) -> f32, libm::sqrtf] {
        assert_eq!(root(0.0).to_bits(), 0);
        assert_eq!(root(-0.0).to_bits(), 0x8000_0000);
        assert!(root(-1.0).is_nan());
        assert!(root(f32::NEG_INFINITY).is_nan());
    }
}

/// Run in release; the dev dependency always forces the software reference.
/// The same test binary runs as wasm32-wasip1.
#[test]
#[ignore = "all 2^32 inputs; run explicitly for a square-root change"]
fn sqrt_all_bit_patterns() {
    for bits in 0..=u32::MAX {
        assert!(same_sqrt(bits, sqrt), "sqrt differs at {bits:08x}");
    }
}

fn old_quat(q: Quat) -> Quat {
    let Quat { x, y, z, w } = q;
    let length = libm::sqrtf(x * x + y * y + z * z + w * w);
    if length > 0.0 && length.is_finite() {
        let k = 1.0 / length;
        Quat {
            x: x * k,
            y: y * k,
            z: z * k,
            w: w * k,
        }
    } else {
        Quat::IDENTITY
    }
}

fn old_vec2(v: Vec2) -> Vec2 {
    let Vec2 { x, y } = v;
    let length = libm::sqrtf(0.0 + x * x + y * y);
    if length > 0.0 && length.is_finite() {
        v / length
    } else {
        Vec2::ZERO
    }
}

fn old_vec3(v: Vec3) -> Vec3 {
    let Vec3 { x, y, z } = v;
    let length = libm::sqrtf(0.0 + x * x + y * y + z * z);
    if length > 0.0 && length.is_finite() {
        v / length
    } else {
        Vec3::ZERO
    }
}

fn quat_bits(Quat { x, y, z, w }: Quat) -> [u32; 4] {
    [x, y, z, w].map(f32::to_bits)
}

fn vec2_bits(Vec2 { x, y }: Vec2) -> [u32; 2] {
    [x, y].map(f32::to_bits)
}

fn vec3_bits(Vec3 { x, y, z }: Vec3) -> [u32; 3] {
    [x, y, z].map(f32::to_bits)
}

fn same_normalization(
    [x, y, z, w]: [f32; 4],
    quat: impl Fn(Quat) -> Quat,
    vec2: impl Fn(Vec2) -> Vec2,
    vec3: impl Fn(Vec3) -> Vec3,
) -> bool {
    let (q, v2, v3) = (Quat { x, y, z, w }, Vec2::new(x, y), Vec3::new(x, y, z));
    quat_bits(quat(q)) == quat_bits(old_quat(q))
        && vec2_bits(vec2(v2)) == vec2_bits(old_vec2(v2))
        && vec3_bits(vec3(v3)) == vec3_bits(old_vec3(v3))
}

fn normalization_inputs(mut check: impl FnMut([f32; 4])) {
    for a in EDGES {
        check([f32::from_bits(a); 4]);
        for b in EDGES {
            for axis in 0..4 {
                let mut v = [f32::from_bits(b); 4];
                v[axis] = f32::from_bits(a);
                check(v);
            }
        }
    }
    let mut seed = 0x1932_ac57;
    for i in 0..1_000_000 {
        check(std::array::from_fn(|_| {
            let bits = next(&mut seed);
            if i % 2 == 0 {
                f32::from_bits(bits)
            } else {
                (bits as i32) as f32 / 268_435_456.0
            }
        }));
    }
}

#[test]
fn normalization_edges_and_seeded_million() {
    normalization_inputs(|v| {
        assert!(
            same_normalization(
                v,
                Quat::normalize,
                Vec2::normalize_or_zero,
                Vec3::normalize_or_zero
            ),
            "normalization differs at {:08x?}",
            v.map(f32::to_bits)
        );
    });
}

#[cfg(debug_assertions)]
#[test]
fn seeded_sqrt_rounding_and_zero_sign_are_refused() {
    assert!(!same_sqrt(2.0f32.to_bits(), |x| f32::from_bits(
        sqrt(x).to_bits() ^ 1
    )));
    assert!(!same_sqrt((-0.0f32).to_bits(), |x| sqrt(x).abs()));
    assert!(!same_sqrt((-1.0f32).to_bits(), |x| sqrt(x.abs())));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_normalization_fallbacks_are_refused() {
    for v in [[0.0; 4], [f32::INFINITY; 4], [f32::NAN; 4]] {
        assert!(!same_normalization(
            v,
            |_| Quat::default(),
            Vec2::normalize_or_zero,
            Vec3::normalize_or_zero
        ));
        assert!(!same_normalization(
            v,
            Quat::normalize,
            |_| Vec2::ONE,
            Vec3::normalize_or_zero
        ));
        assert!(!same_normalization(
            v,
            Quat::normalize,
            Vec2::normalize_or_zero,
            |_| Vec3::ONE
        ));
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_division_rewrites_are_refused() {
    let (mut q_refused, mut v2_refused, mut v3_refused) = (false, false, false);
    normalization_inputs(|v| {
        q_refused |= !same_normalization(
            v,
            |q| {
                let l = q.length();
                if l > 0.0 && l.is_finite() {
                    Quat {
                        x: q.x / l,
                        y: q.y / l,
                        z: q.z / l,
                        w: q.w / l,
                    }
                } else {
                    Quat::IDENTITY
                }
            },
            Vec2::normalize_or_zero,
            Vec3::normalize_or_zero,
        );
        v2_refused |= !same_normalization(
            v,
            Quat::normalize,
            |v| {
                let l = v.length();
                if l > 0.0 && l.is_finite() {
                    v * (1.0 / l)
                } else {
                    Vec2::ZERO
                }
            },
            Vec3::normalize_or_zero,
        );
        v3_refused |= !same_normalization(v, Quat::normalize, Vec2::normalize_or_zero, |v| {
            let l = v.length();
            if l > 0.0 && l.is_finite() {
                v * (1.0 / l)
            } else {
                Vec3::ZERO
            }
        });
    });
    assert!(q_refused && v2_refused && v3_refused);
}

fn tiny_endpoints(admit: fn(Quat) -> Quat) -> Result<(), u32> {
    let edge = f32::MIN_POSITIVE.sqrt().to_bits();
    let half_turn = Quat {
        x: 1.0,
        ..Quat::default()
    };
    for (bits, expected) in [
        (57 << 23, Quat::IDENTITY),
        (edge - 1, Quat::IDENTITY),
        (edge, half_turn),
        (edge + 1, half_turn),
    ] {
        let q = Quat {
            x: f32::from_bits(bits),
            ..Quat::default()
        };
        if admit(q) != expected {
            return Err(q.dot(q).to_bits());
        }
    }
    Ok(())
}

#[test]
fn subnormal_squared_rotations_have_no_length() {
    assert_eq!(tiny_endpoints(Quat::unit), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_normalizing_a_subnormal_square_is_refused() {
    assert_eq!(tiny_endpoints(Quat::normalize), Err(0x200));
}

#[test]
fn normalization_at_the_unit_rounding_boundaries() {
    let one = 1.0f32.to_bits();
    let vectors = [
        (one - 1, 1.0 / 4096.0, f32::from_bits(one - 1)),
        (one, 0.0, 1.0),
        (one + 1, 0.00035, 1.0),
        (one + 2, 1.0 / 2048.0, 1.0),
    ];
    for (square, z, w) in vectors {
        let q = Quat {
            x: -0.0,
            y: 0.0,
            z,
            w,
        };
        assert_eq!(q.dot(q).to_bits(), square);
        let expected = quat_bits(old_quat(q));
        assert_eq!(quat_bits(q.normalize()), expected);
        assert_eq!(quat_bits(q) == expected, square == one || square == one + 1);
    }
}
