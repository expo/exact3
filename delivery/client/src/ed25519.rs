//! Pure-Rust `#![forbid(unsafe_code)]` RFC 8032 verify-only Ed25519 verifier
//! backed by `sha2::Sha512` (zero `ring` dependency, `wasm32`-compatible).
use exact_trust::Ed25519Verifier;
use sha2::{Digest, Sha512};

/// Pure-Rust verify-only Ed25519 signature verifier implementing
/// `exact_trust::Ed25519Verifier` without linking `ring` or native crypto.
#[derive(Clone, Copy, Debug, Default)]
pub struct PureEd25519Verifier;

impl Ed25519Verifier for PureEd25519Verifier {
    fn verify(&self, public_key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
        verify_ed25519(public_key, message, signature)
    }
}

type Fe = [i64; 16];
type Point = [Fe; 4]; // Extended twisted Edwards coordinates (X, Y, Z, T)

const FE_ZERO: Fe = [0; 16];
const FE_ONE: Fe = [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

// d = -121665 / 121666 mod (2^255 - 19)
const D: Fe = [
    0x78a3, 0x1359, 0x4dca, 0x75eb, 0xd8ab, 0x4141, 0x0a4d, 0x0070, 0xe898, 0x7779, 0x4079, 0x8cc7,
    0xfe73, 0x2b6f, 0x6cee, 0x5203,
];
// 2 * d mod p
const D2: Fe = [
    0xf159, 0x26b2, 0x9b94, 0xebd6, 0xb156, 0x8283, 0x149a, 0x00e0, 0xd130, 0xeef3, 0x80f2, 0x198e,
    0xfce7, 0x56df, 0xd9dc, 0x2406,
];
// sqrt(-1) mod p = 2^((p - 1) / 4) mod p
const SQRT_M1: Fe = [
    0xa0b0, 0x4a0e, 0x1b27, 0xc4ee, 0xe478, 0xad2f, 0x1806, 0x2f43, 0xd7a7, 0x3dfb, 0x0099, 0x2b4d,
    0xdf0b, 0x4fc1, 0x2480, 0x2b83,
];
// Standard RFC 8032 basepoint B = (BX, BY)
const BX: Fe = [
    0xd51a, 0x8f25, 0x2d60, 0xc956, 0xa7b2, 0x9525, 0xc760, 0x692c, 0xdc5c, 0xfdd6, 0xe231, 0xc0a4,
    0x53fe, 0xcd6e, 0x36d3, 0x2169,
];
const BY: Fe = [
    0x6658, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666,
    0x6666, 0x6666, 0x6666, 0x6666,
];

// Group order L = 2^252 + 27742317777372353535851937790883648493 (little-endian bytes)
const L_BYTES: [u8; 32] = [
    0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10,
];

// Field prime p = 2^255 - 19 (little-endian bytes)
const P_BYTES: [u8; 32] = [
    0xed, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
];

fn lt_le(a: &[u8; 32], b: &[u8; 32]) -> bool {
    for i in (0..32).rev() {
        if a[i] != b[i] {
            return a[i] < b[i];
        }
    }
    false
}

fn car25519(o: &mut Fe) {
    for i in 0..16 {
        o[i] += 1 << 16;
        let c = o[i] >> 16;
        if i < 15 {
            o[i + 1] += c - 1;
        } else {
            o[0] += 38 * (c - 1);
        }
        o[i] -= c << 16;
    }
}

fn sel25519(p: &mut Fe, q: &mut Fe, b: i64) {
    let c = !(b - 1);
    for i in 0..16 {
        let t = c & (p[i] ^ q[i]);
        p[i] ^= t;
        q[i] ^= t;
    }
}

fn fe_add(a: &Fe, b: &Fe) -> Fe {
    let mut o = FE_ZERO;
    for i in 0..16 {
        o[i] = a[i] + b[i];
    }
    o
}

fn fe_sub(a: &Fe, b: &Fe) -> Fe {
    let mut o = FE_ZERO;
    for i in 0..16 {
        o[i] = a[i] - b[i];
    }
    o
}

fn fe_mul(a: &Fe, b: &Fe) -> Fe {
    let mut t = [0i64; 31];
    for i in 0..16 {
        for j in 0..16 {
            t[i + j] += a[i] * b[j];
        }
    }
    for i in 0..15 {
        t[i] += 38 * t[i + 16];
    }
    let mut o = FE_ZERO;
    o.copy_from_slice(&t[..16]);
    car25519(&mut o);
    car25519(&mut o);
    o
}

fn fe_sq(a: &Fe) -> Fe {
    fe_mul(a, a)
}

fn fe_inv(i: &Fe) -> Fe {
    let mut c = *i;
    for a in (0..=253).rev() {
        c = fe_sq(&c);
        if a != 2 && a != 4 {
            c = fe_mul(&c, i);
        }
    }
    c
}

fn fe_pow2523(i: &Fe) -> Fe {
    let mut c = *i;
    for a in (0..=250).rev() {
        c = fe_sq(&c);
        if a != 1 {
            c = fe_mul(&c, i);
        }
    }
    c
}

fn pack25519(n: &Fe) -> [u8; 32] {
    let mut t = *n;
    car25519(&mut t);
    car25519(&mut t);
    car25519(&mut t);
    let mut m = FE_ZERO;
    for _ in 0..2 {
        m[0] = t[0] - 0xffed;
        for i in 1..15 {
            m[i] = t[i] - 0xffff - ((m[i - 1] >> 16) & 1);
            m[i - 1] &= 0xffff;
        }
        m[15] = t[15] - 0x7fff - ((m[14] >> 16) & 1);
        let b = (m[15] >> 16) & 1;
        m[14] &= 0xffff;
        sel25519(&mut t, &mut m, 1 - b);
    }
    let mut out = [0u8; 32];
    for i in 0..16 {
        out[2 * i] = (t[i] & 0xff) as u8;
        out[2 * i + 1] = ((t[i] >> 8) & 0xff) as u8;
    }
    out
}

fn fe_eq(a: &Fe, b: &Fe) -> bool {
    pack25519(a) == pack25519(b)
}

fn unpack_fe_strict(bytes: &[u8; 32]) -> Option<(Fe, u8)> {
    let sign = (bytes[31] >> 7) & 1;
    let mut y_bytes = *bytes;
    y_bytes[31] &= 0x7f;
    if !lt_le(&y_bytes, &P_BYTES) {
        return None;
    }
    let mut y = FE_ZERO;
    for i in 0..16 {
        y[i] = i64::from(y_bytes[2 * i]) + (i64::from(y_bytes[2 * i + 1]) << 8);
    }
    Some((y, sign))
}

fn unpack_point(bytes: &[u8; 32]) -> Option<Point> {
    let (y, sign) = unpack_fe_strict(bytes)?;
    let y2 = fe_sq(&y);
    let u = fe_sub(&y2, &FE_ONE);
    let v = fe_add(&fe_mul(&D, &y2), &FE_ONE);
    let v2 = fe_sq(&v);
    let v3 = fe_mul(&v2, &v);
    let v4 = fe_sq(&v2);
    let v7 = fe_mul(&v4, &v3);
    let uv7 = fe_mul(&u, &v7);
    let mut x = fe_mul(&fe_mul(&u, &v3), &fe_pow2523(&uv7));

    let vx2 = fe_mul(&v, &fe_sq(&x));
    if !fe_eq(&vx2, &u) {
        let neg_u = fe_sub(&FE_ZERO, &u);
        if fe_eq(&vx2, &neg_u) {
            x = fe_mul(&x, &SQRT_M1);
        } else {
            return None;
        }
    }
    let x_packed = pack25519(&x);
    let x_is_zero = x_packed.iter().all(|&b| b == 0);
    if x_is_zero && sign == 1 {
        return None;
    }
    if (x_packed[0] & 1) != sign {
        x = fe_sub(&FE_ZERO, &x);
    }
    Some([x, y, FE_ONE, fe_mul(&x, &y)])
}

fn pack_point(p: &Point) -> [u8; 32] {
    let zi = fe_inv(&p[2]);
    let tx = fe_mul(&p[0], &zi);
    let ty = fe_mul(&p[1], &zi);
    let mut out = pack25519(&ty);
    out[31] ^= (pack25519(&tx)[0] & 1) << 7;
    out
}

fn point_add(p: &Point, q: &Point) -> Point {
    let a = fe_mul(&fe_sub(&p[1], &p[0]), &fe_sub(&q[1], &q[0]));
    let b = fe_mul(&fe_add(&p[1], &p[0]), &fe_add(&q[1], &q[0]));
    let c = fe_mul(&fe_mul(&p[3], &q[3]), &D2);
    let d = fe_mul(&fe_mul(&p[2], &q[2]), &fe_add(&FE_ONE, &FE_ONE));
    let e = fe_sub(&b, &a);
    let f = fe_sub(&d, &c);
    let g = fe_add(&d, &c);
    let h = fe_add(&b, &a);
    [
        fe_mul(&e, &f),
        fe_mul(&h, &g),
        fe_mul(&g, &f),
        fe_mul(&e, &h),
    ]
}

fn cswap(p: &mut Point, q: &mut Point, b: i64) {
    for i in 0..4 {
        sel25519(&mut p[i], &mut q[i], b);
    }
}

fn scalar_mul(base: &Point, scalar: &[u8; 32]) -> Point {
    let mut p: Point = [FE_ZERO, FE_ONE, FE_ONE, FE_ZERO];
    let mut q = *base;
    for i in (0..256).rev() {
        let b = i64::from((scalar[i >> 3] >> (i & 7)) & 1);
        cswap(&mut p, &mut q, b);
        q = point_add(&q, &p);
        p = point_add(&p, &p);
        cswap(&mut p, &mut q, b);
    }
    p
}

fn mod_l(bytes: &[u8; 64]) -> [u8; 32] {
    let mut x = [0i64; 64];
    for i in 0..64 {
        x[i] = i64::from(bytes[i]);
    }
    for i in (32..64).rev() {
        let mut carry = 0i64;
        for j in (i - 32)..(i - 12) {
            x[j] += carry - 16 * x[i] * i64::from(L_BYTES[j - (i - 32)]);
            carry = (x[j] + 128) >> 8;
            x[j] -= carry << 8;
        }
        x[i - 12] += carry;
        x[i] = 0;
    }
    let mut carry = 0i64;
    for j in 0..32 {
        x[j] += carry - (x[31] >> 4) * i64::from(L_BYTES[j]);
        carry = x[j] >> 8;
        x[j] &= 255;
    }
    for j in 0..32 {
        x[j] -= carry * i64::from(L_BYTES[j]);
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        x[i + 1] += x[i] >> 8;
        out[i] = (x[i] & 255) as u8;
    }
    out
}

pub(crate) fn verify_ed25519(public_key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
    let r_bytes: [u8; 32] = signature[..32].try_into().unwrap();
    let s_bytes: [u8; 32] = signature[32..].try_into().unwrap();
    if !lt_le(&s_bytes, &L_BYTES) {
        return false;
    }
    let Some(a_point) = unpack_point(public_key) else {
        return false;
    };
    let Some(r_point) = unpack_point(&r_bytes) else {
        return false;
    };

    let mut hasher = Sha512::new();
    hasher.update(r_bytes);
    hasher.update(public_key);
    hasher.update(message);
    let digest = hasher.finalize();
    let mut h_bytes = [0u8; 64];
    h_bytes.copy_from_slice(&digest);
    let k = mod_l(&h_bytes);

    let base: Point = [BX, BY, FE_ONE, fe_mul(&BX, &BY)];
    let lhs = scalar_mul(&base, &s_bytes);
    let rhs = point_add(&r_point, &scalar_mul(&a_point, &k));
    pack_point(&lhs) == pack_point(&rhs)
}
