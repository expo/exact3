//! Explicit shared numeric formatting table for Rust and Web JS (`LLP 1210.000` D3.2).
//!
//! Avoids locale- and runtime-divergent `Intl.NumberFormat` so native (`#![no_std]` + `libm`)
//! and browser outputs agree byte-for-byte on formatted numbers, currency, percentages,
//! and compact values.

use alloc::format;
use alloc::string::{String, ToString};

/// Closed numeric format specifier shared verbatim with `web/src/sdui/cell-graph.mjs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum NumFmt {
    Plain = 0,
    Fixed0 = 1,
    Fixed1 = 2,
    Fixed2 = 3,
    Usd = 4,
    UsdWhole = 5,
    Percent0 = 6,
    Percent1 = 7,
    Percent2 = 8,
    Compact = 9,
}

impl NumFmt {
    pub fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::Plain),
            1 => Some(Self::Fixed0),
            2 => Some(Self::Fixed1),
            3 => Some(Self::Fixed2),
            4 => Some(Self::Usd),
            5 => Some(Self::UsdWhole),
            6 => Some(Self::Percent0),
            7 => Some(Self::Percent1),
            8 => Some(Self::Percent2),
            9 => Some(Self::Compact),
            _ => None,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "plain" | "" => Some(Self::Plain),
            "fixed0" | "int" => Some(Self::Fixed0),
            "fixed1" => Some(Self::Fixed1),
            "fixed2" => Some(Self::Fixed2),
            "USD" | "usd" => Some(Self::Usd),
            "USD0" | "usd0" | "usd_whole" => Some(Self::UsdWhole),
            "pct0" | "percent0" => Some(Self::Percent0),
            "pct1" | "percent1" => Some(Self::Percent1),
            "pct2" | "percent2" | "pct" | "percent" => Some(Self::Percent2),
            "compact" => Some(Self::Compact),
            _ => None,
        }
    }
}

/// Canonicalize `-0.0` to `+0.0` and non-finite values for deterministic formatting and equality.
#[inline]
pub fn canonical_f64(v: f64) -> f64 {
    if v == 0.0 {
        0.0
    } else if v.is_nan() {
        f64::NAN
    } else {
        v
    }
}

/// Bit-exact canonical equality (`-0.0 == +0.0`, `NaN == NaN` for early-cutoff memoization).
#[inline]
pub fn canonical_eq(a: f64, b: f64) -> bool {
    if a.is_nan() && b.is_nan() {
        true
    } else {
        canonical_f64(a).to_bits() == canonical_f64(b).to_bits()
    }
}

/// Round half away from zero at `decimals` fractional digits (deterministic across Rust and JS).
fn round_scaled(abs_val: f64, decimals: u32) -> (u128, u128) {
    let scale = match decimals {
        0 => 1.0,
        1 => 10.0,
        2 => 100.0,
        _ => 1000.0,
    };
    let scaled = libm::floor(abs_val * scale + 0.5 + 1e-12);
    let capped = if scaled >= 1e30 { 1e30 } else { scaled } as u128;
    let div = scale as u128;
    (capped / div, capped % div)
}

fn format_grouped_int(mut n: u128) -> String {
    if n == 0 {
        return String::from("0");
    }
    let mut digits = alloc::vec::Vec::new();
    let mut count = 0usize;
    while n > 0 {
        if count > 0 && count % 3 == 0 {
            digits.push(b',');
        }
        digits.push(b'0' + (n % 10) as u8);
        n /= 10;
        count += 1;
    }
    digits.reverse();
    String::from_utf8(digits).unwrap_or_default()
}

fn format_fixed(value: f64, decimals: u32, grouped: bool) -> String {
    let v = canonical_f64(value);
    if !v.is_finite() {
        return String::from("—");
    }
    let neg = v.is_sign_negative();
    let (whole, frac) = round_scaled(libm::fabs(v), decimals);
    let neg_str = if neg && (whole > 0 || frac > 0) {
        "-"
    } else {
        ""
    };
    let int_part = if grouped {
        format_grouped_int(whole)
    } else {
        whole.to_string()
    };
    match decimals {
        0 => format!("{neg_str}{int_part}"),
        1 => format!("{neg_str}{int_part}.{frac:01}"),
        2 => format!("{neg_str}{int_part}.{frac:02}"),
        _ => format!("{neg_str}{int_part}.{frac:03}"),
    }
}

/// Formats `value` using the explicit cross-host formatting table.
/// Non-finite inputs (`NaN`, `±Inf`) deterministically yield `"—"`.
pub fn format_number(value: f64, fmt: NumFmt) -> String {
    let v = canonical_f64(value);
    if !v.is_finite() {
        return String::from("—");
    }
    match fmt {
        NumFmt::Plain => {
            if libm::fabs(v) < 1e15 && libm::fabs(v - libm::trunc(v)) < 1e-12 {
                format_fixed(v, 0, false)
            } else {
                let s = format_fixed(v, 2, false);
                if let Some(trimmed) = s.strip_suffix(".00") {
                    trimmed.to_string()
                } else if s.contains('.') && s.ends_with('0') {
                    s[..s.len() - 1].to_string()
                } else {
                    s
                }
            }
        }
        NumFmt::Fixed0 => format_fixed(v, 0, false),
        NumFmt::Fixed1 => format_fixed(v, 1, false),
        NumFmt::Fixed2 => format_fixed(v, 2, false),
        NumFmt::Usd => {
            let neg = v < 0.0;
            let body = format_fixed(libm::fabs(v), 2, true);
            if neg && body != "0.00" {
                format!("-${body}")
            } else {
                format!("${body}")
            }
        }
        NumFmt::UsdWhole => {
            let neg = v < 0.0;
            let body = format_fixed(libm::fabs(v), 0, true);
            if neg && body != "0" {
                format!("-${body}")
            } else {
                format!("${body}")
            }
        }
        NumFmt::Percent0 => format!("{}%", format_fixed(v * 100.0, 0, false)),
        NumFmt::Percent1 => format!("{}%", format_fixed(v * 100.0, 1, false)),
        NumFmt::Percent2 => format!("{}%", format_fixed(v * 100.0, 2, false)),
        NumFmt::Compact => {
            let abs = libm::fabs(v);
            let sign = if v < 0.0 { "-" } else { "" };
            if abs >= 1_000_000_000.0 {
                format!("{sign}{}B", format_fixed(abs / 1_000_000_000.0, 1, false))
            } else if abs >= 1_000_000.0 {
                format!("{sign}{}M", format_fixed(abs / 1_000_000.0, 1, false))
            } else if abs >= 1_000.0 {
                format!("{sign}{}K", format_fixed(abs / 1_000.0, 1, false))
            } else {
                format_fixed(v, 0, false)
            }
        }
    }
}
