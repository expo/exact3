//! Calendar dates and wall times: `calendarDiff`, the wall time every date and time entry
//! formats, and `formatTime` in `en-US`.
use alloc::string::String;

/// A `YYYY-MM-DD` date (years 0 through 9999, a real day of the month).
pub fn iso_date(s: &str) -> Option<(i64, i64, i64)> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |r: core::ops::Range<usize>| {
        b[r.clone()]
            .iter()
            .all(u8::is_ascii_digit)
            .then(|| s[r].parse::<i64>().ok())?
    };
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    ((1..=12).contains(&m) && d >= 1 && d <= days[m as usize - 1]).then_some((y, m, d))
}

/// `calendarDiff(from, to, unit)` (LLP 1102 §3.4): the whole years or months
/// from `from` to `to`, counted as an age is — a period completes when the
/// later date's month and day (for months, its day) reach the earlier
/// date's — and negated when `to` is earlier, as `Temporal.PlainDate.prototype
///.until` counts with `largestUnit` years or months. `None` for a date that
/// is not `YYYY-MM-DD`.
pub fn calendar_diff(from: &str, to: &str, months: bool) -> Option<i64> {
    let (a, b) = (iso_date(from)?, iso_date(to)?);
    let (early, late, sign) = if b < a { (b, a, -1) } else { (a, b, 1) };
    let n = if months {
        (late.0 - early.0) * 12 + (late.1 - early.1) - i64::from(late.2 < early.2)
    } else {
        (late.0 - early.0) - i64::from((late.1, late.2) < (early.1, early.2))
    };
    Some(sign * n)
}

/// The first and last wall times a date or time is formatted at:
/// 0001-01-01T00:00 and 9999-12-31T23:59:59.999 (LLP 1054.000.003 D7).
const FIRST_WALL_MS: f64 = -62_135_596_800_000.0;
const LAST_WALL_MS: f64 = 253_402_300_799_999.0;

/// The wall time of `epoch_ms` at `utc_offset` minutes east, in the one
/// order LLP 1054.000.003 D7 names:
/// 1. a non-finite argument, or an offset past ±18 h, is invalid;
/// 2. the instant is clipped first, as ECMA-262's TimeClip does (truncated
///    toward zero, so `-0.5` is the epoch), as `new Date(epochMs)` is;
/// 3. then shifted by `utc_offset × 60,000` ms, as a fixed-offset
///    `timeZone` shifts it;
/// 4. and the shifted wall time must fall in years 1–9999.
///
/// There is no zero sentinel: `0` is 1970-01-01T00:00Z, as it is to `Intl`.
/// `None` is invalid, which every entry prints as `""`.
pub fn wall_ms(epoch_ms: f64, utc_offset: f64) -> Option<f64> {
    if !epoch_ms.is_finite() || !utc_offset.is_finite() || utc_offset.abs() > 1080.0 {
        return None;
    }
    #[cfg(not(exact_core_no_std))]
    let wall = epoch_ms.trunc() + utc_offset * 60_000.0;
    #[cfg(exact_core_no_std)]
    let wall = libm::trunc(epoch_ms) + utc_offset * 60_000.0;
    (FIRST_WALL_MS..=LAST_WALL_MS)
        .contains(&wall)
        .then_some(wall)
}

/// `formatTime(epochMs, utcOffset, style)` in `en-US`: `h:mm AM` for `"short"`, as
/// `Intl.DateTimeFormat("en-US", { timeStyle: "short" })` prints it in a fixed-offset
/// zone with U+0020 before the day period, and `hh:mm AM` for `"2-digit"`, as
/// `{ hour: "2-digit", minute: "2-digit" }` prints it; `""` for a wall time out of range
/// (@ref LLP 1054.000.003 D1, D7).
pub fn format_time(epoch_ms: f64, utc_offset: f64, two_digit: bool) -> String {
    let Some(wall) = wall_ms(epoch_ms, utc_offset) else {
        return String::new();
    };
    #[cfg(not(exact_core_no_std))]
    let (rem, floor) = (wall.rem_euclid(86_400_000.0), f64::floor as fn(f64) -> f64);
    #[cfg(exact_core_no_std)]
    let (rem, floor) = (
        {
            let mut rem = libm::fmod(wall, 86_400_000.0);
            if rem < 0.0 {
                rem += 86_400_000.0;
            }
            rem
        },
        libm::floor as fn(f64) -> f64,
    );
    let rem = if rem >= 86_400_000.0 { 0.0 } else { rem };
    let minutes = floor(rem / 60_000.0) as u32;
    let (hours, minutes) = (minutes / 60, minutes % 60);
    let (h12, suffix) = match hours {
        0 => (12, " AM"),
        1..=11 => (hours, " AM"),
        12 => (12, " PM"),
        _ => (hours - 12, " PM"),
    };
    let mut out = String::with_capacity(8);
    if two_digit && h12 < 10 {
        out.push('0');
    }
    exact_num::push_js(f64::from(h12), &mut out);
    out.push(':');
    out.push(char::from(b'0' + (minutes / 10) as u8));
    out.push(char::from(b'0' + (minutes % 10) as u8));
    out.push_str(suffix);
    out
}
