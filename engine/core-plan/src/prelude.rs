#[allow(unused_imports)]
pub(crate) use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

#[inline]
pub(crate) fn is_whole(n: f64) -> bool {
    if !n.is_finite() {
        return false;
    }
    if n.abs() >= 4503599627370496.0 {
        return true;
    }
    (n as i64 as f64) == n
}

#[inline]
pub(crate) fn ceil_f64(n: f64) -> f64 {
    if !n.is_finite() || n.abs() >= 4503599627370496.0 {
        return n;
    }
    let t = n as i64 as f64;
    if n > t {
        t + 1.0
    } else {
        t
    }
}

#[inline]
pub(crate) fn round_f64(n: f64) -> f64 {
    if !n.is_finite() || n.abs() >= 4503599627370496.0 {
        return n;
    }
    let t = n as i64 as f64;
    let f = n - t;
    if f.abs() >= 0.5 {
        t + 1.0_f64.copysign(n)
    } else {
        t
    }
}
