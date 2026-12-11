//! Live `<time datetime=...>` formatting, measurement width reservation, and tick scheduling.
//! Mirrors `exact_kernel::time` and `exact_runner::runner::live_time` (`LLP 1126 D6`).
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use crate::vocab::PropId;
use alloc::collections::{BTreeMap, BTreeSet};
use exact_core::{CoreFault, SlotId, TimeWrite, Turn};
use exact_num::date::{civil, MONTHS, WEEKDAYS};

/// Named presentations of an instant.
const FORMATS: &[&str] = &[
    "relative",
    "timer",
    "countdown",
    "date-short",
    "date-medium",
    "date-long",
    "date-full",
    "time-short",
    "time-medium",
];

#[cfg(not(exact_core_no_std))]
fn f64_floor(x: f64) -> f64 {
    x.floor()
}
#[cfg(exact_core_no_std)]
fn f64_floor(x: f64) -> f64 {
    libm::floor(x)
}

#[cfg(not(exact_core_no_std))]
fn f64_ceil(x: f64) -> f64 {
    x.ceil()
}
#[cfg(exact_core_no_std)]
fn f64_ceil(x: f64) -> f64 {
    libm::ceil(x)
}

#[cfg(not(exact_core_no_std))]
fn f64_round(x: f64) -> f64 {
    x.round()
}
#[cfg(exact_core_no_std)]
fn f64_round(x: f64) -> f64 {
    libm::round(x)
}

#[cfg(not(exact_core_no_std))]
fn f64_rem_euclid(a: f64, b: f64) -> f64 {
    a.rem_euclid(b)
}
#[cfg(exact_core_no_std)]
fn f64_rem_euclid(a: f64, b: f64) -> f64 {
    let r = libm::fmod(a, b);
    if r < 0.0 {
        r + b.abs()
    } else {
        r
    }
}

fn pow10(exp: u32) -> f64 {
    let mut out = 1.0;
    for _ in 0..exp {
        out *= 10.0;
    }
    out
}

#[derive(Clone, Copy)]
struct TimeRequest<'a> {
    datetime: f64,
    now: f64,
    format: &'a str,
    locale: &'a str,
    time_zone: &'a str,
    utc_offset: f64,
}

/// Contract dates have Gregorian years 1 through 9999.
pub(crate) fn instant(n: f64) -> bool {
    n.is_finite() && (-62_135_596_800_000.0..=253_402_300_799_999.0).contains(&n)
}

fn seconds(r: &TimeRequest<'_>) -> u64 {
    let delta = r.datetime - r.now;
    if r.format == "countdown" {
        f64_ceil(delta.max(0.0) / 1000.0) as u64
    } else {
        f64_floor(delta.abs() / 1000.0) as u64
    }
}

fn relative(delta: f64) -> (i64, &'static str) {
    let minutes = f64_ceil(delta / 60_000.0);
    let (divisor, unit) = if minutes.abs() < 60.0 {
        (1.0, "minute")
    } else if minutes.abs() < 1440.0 {
        (60.0, "hour")
    } else if minutes.abs() < 43_200.0 {
        (1440.0, "day")
    } else if minutes.abs() < 525_600.0 {
        (43_200.0, "month")
    } else {
        (525_600.0, "year")
    };
    (f64_round(minutes / divisor) as i64, unit)
}

fn duration_shape(r: &TimeRequest<'_>) -> u32 {
    let hours = seconds(r) / 3600;
    if hours == 0 {
        0
    } else {
        hours.ilog10() + 1
    }
}

fn relative_delay(datetime: f64, now: f64) -> f64 {
    let minutes = f64_ceil((datetime - now) / 60_000.0);
    let current = relative(datetime - now);
    let mut lo = 1;
    let mut hi = 525_600;
    while lo < hi {
        let mid = (lo + hi) / 2;
        if relative((minutes - f64::from(mid)) * 60_000.0) == current {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    60_000.0 - f64_rem_euclid(now - datetime, 60_000.0) + f64::from(lo - 1) * 60_000.0
}

fn english(r: &TimeRequest<'_>) -> Option<String> {
    if r.format == "relative-reservation" {
        return Some(
            if r.now > r.datetime {
                "59 min, 59 sec ago"
            } else {
                "in 59 min, 59 sec"
            }
            .into(),
        );
    }
    if !instant(r.datetime) || !FORMATS.contains(&r.format) {
        return None;
    }
    if matches!(r.format, "timer" | "countdown") {
        let s = seconds(r);
        return Some(if s >= 3600 {
            format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
        } else {
            format!("{:02}:{:02}", s / 60, s % 60)
        });
    }
    if r.format == "relative" {
        let (n, unit) = relative(r.datetime - r.now);
        if n == 0 {
            return Some("now".into());
        }
        let unit = match unit {
            "minute" => "min.",
            "hour" => "hr.",
            "month" => "mo.",
            "year" => "yr.",
            _ => {
                if n.abs() == 1 {
                    "day"
                } else {
                    "days"
                }
            }
        };
        return Some(if n < 0 {
            format!("{} {unit} ago", n.abs())
        } else {
            format!("in {n} {unit}")
        });
    }
    let wall = r.datetime + r.utc_offset * 60_000.0;
    let days = f64_floor(wall / 86_400_000.0) as i64;
    let (year, month, day) = civil(days);
    let name = MONTHS[month as usize - 1];
    Some(match r.format {
        "date-short" => format!("{month}/{day}/{:02}", year % 100),
        "date-medium" => format!("{} {day}, {year}", &name[..3]),
        "date-long" => format!("{name} {day}, {year}"),
        "date-full" => format!(
            "{}, {name} {day}, {year}",
            WEEKDAYS[(days + 4).rem_euclid(7) as usize]
        ),
        _ => {
            let rem = f64_rem_euclid(wall, 86_400_000.0);
            let rem = if rem >= 86_400_000.0 { 0.0 } else { rem };
            let s = (rem / 1000.0) as u64;
            let h = s / 3600;
            let period = if h < 12 { "AM" } else { "PM" };
            let h = if h % 12 == 0 { 12 } else { h % 12 };
            if r.format == "time-short" {
                format!("{h}:{:02} {period}", s / 60 % 60)
            } else {
                format!("{h}:{:02}:{:02} {period}", s / 60 % 60, s % 60)
            }
        }
    })
}

fn reservation(r: &TimeRequest<'_>) -> String {
    if r.format == "relative" {
        let mut values = Vec::new();
        for sign in [-1.0, 1.0] {
            let q = TimeRequest {
                datetime: 0.0,
                now: sign * 3_599_000.0,
                format: "relative-reservation",
                ..*r
            };
            if let Some(v) = english(&q) {
                values.push(v);
            }
        }
        for minutes in [
            59.0,
            23.0 * 60.0,
            29.0 * 1440.0,
            11.0 * 43_200.0,
            9998.0 * 525_600.0,
        ] {
            for sign in [-1.0, 1.0] {
                let q = TimeRequest {
                    datetime: 0.0,
                    now: sign * minutes * 60_000.0,
                    ..*r
                };
                if let Some(v) = english(&q) {
                    values.push(v);
                }
            }
        }
        return values.join("\n");
    }
    if matches!(r.format, "timer" | "countdown") {
        let mut values = Vec::new();
        let model = if r.format == "timer" {
            english(&TimeRequest {
                datetime: 0.0,
                now: 3_600_000.0 * pow10(duration_shape(r)),
                ..*r
            })
        } else {
            english(r)
        };
        if let Some(model) = model {
            let digits: Vec<_> = (0..=9)
                .filter_map(|d| {
                    english(&TimeRequest {
                        datetime: 0.0,
                        now: f64::from(d) * 1000.0,
                        format: "timer",
                        ..*r
                    })
                    .and_then(|s| s.chars().rev().find(|c| c.is_numeric()))
                })
                .collect();
            if digits.len() == 10
                && digits
                    .iter()
                    .enumerate()
                    .all(|(i, d)| !digits[..i].contains(d))
            {
                for digit in &digits {
                    values.push(
                        model
                            .chars()
                            .map(|c| if digits.contains(&c) { *digit } else { c })
                            .collect(),
                    );
                }
            }
            values.push(model);
        }
        return values.join("\n");
    }
    english(r).unwrap_or_default()
}

/// Wall clock origin and locale context for `<time datetime=...>`.
#[derive(Clone, Debug, PartialEq)]
pub struct TimeContext {
    pub epoch_at_zero: f64,
    pub utc_offset: f64,
    pub locale: String,
    pub time_zone: String,
}

impl Default for TimeContext {
    fn default() -> Self {
        Self {
            epoch_at_zero: 0.0,
            utc_offset: 0.0,
            locale: "en-US".into(),
            time_zone: "UTC".into(),
        }
    }
}

impl TimeContext {
    pub fn from_host_facts(facts: &exact_core_data::host_facts::HostFacts) -> Self {
        Self {
            epoch_at_zero: facts.epoch_at_zero,
            utc_offset: facts.utc_offset,
            locale: facts.locale.clone(),
            time_zone: facts.time_zone.clone(),
        }
    }

    fn key(&self) -> String {
        format!(
            "{}/{}/{}/{}",
            self.epoch_at_zero, self.utc_offset, self.locale, self.time_zone
        )
    }
}

#[derive(Clone, Default)]
struct LiveNode {
    is_time: bool,
    datetime: Option<f64>,
    format: Option<String>,
    due: Option<f64>,
    text: Option<String>,
    reserve: Option<String>,
    reservation_key: String,
    context: String,
    duration_shape: u32,
}

/// Tracked live `<time>` nodes for one session. Cloned and staged inside each turn so a
/// refused transaction leaves the committed set untouched.
#[derive(Clone, Default)]
pub(crate) struct LiveTimes {
    pub(crate) context: TimeContext,
    nodes: BTreeMap<SlotId, LiveNode>,
}

impl LiveTimes {
    pub(crate) fn due(&self) -> Option<f64> {
        self.nodes.values().filter_map(|v| v.due).reduce(f64::min)
    }

    pub(crate) fn has_text(&self, id: SlotId) -> bool {
        self.nodes.get(&id).is_some_and(|v| v.text.is_some())
    }

    /// Observe staged property writes on `turn`, format every created/changed/due `<time>`
    /// node, and stage its text and measurement reservation onto `turn`.
    pub(crate) fn stage(
        &self,
        turn: &mut Turn<'_>,
        names: &mut exact_core::scene_names::Names,
        now_ms: f64,
        context: &TimeContext,
    ) -> Result<(Self, bool), CoreFault> {
        let mut next = self.clone();
        next.context = context.clone();
        let mut changed = BTreeSet::new();
        turn.for_each_time_write(
            PropId::Datetime as u16,
            PropId::TimeFormat as u16,
            |id, write| match write {
                TimeWrite::Removed => {
                    next.nodes.remove(&id);
                    changed.remove(&id);
                }
                TimeWrite::Tag(tag) => {
                    let is_time = tag == Some("time");
                    if is_time {
                        let entry = next.nodes.entry(id).or_default();
                        if !entry.is_time {
                            entry.is_time = true;
                            changed.insert(id);
                        }
                    } else if let Some(entry) = next.nodes.get_mut(&id) {
                        if entry.is_time {
                            entry.is_time = false;
                            changed.insert(id);
                        }
                    }
                }
                TimeWrite::Datetime(dt) => {
                    let prev = next.nodes.get(&id).and_then(|e| e.datetime);
                    let same = match (prev, dt) {
                        (Some(a), Some(b)) => a.to_bits() == b.to_bits(),
                        (None, None) => true,
                        _ => false,
                    };
                    if !same && (dt.is_some() || next.nodes.contains_key(&id)) {
                        next.nodes.entry(id).or_default().datetime = dt;
                        changed.insert(id);
                    }
                }
                TimeWrite::Format(fmt) => {
                    let prev = next.nodes.get(&id).and_then(|e| e.format.as_deref());
                    if prev != fmt && (fmt.is_some() || next.nodes.contains_key(&id)) {
                        next.nodes.entry(id).or_default().format = fmt.map(Into::into);
                        changed.insert(id);
                    }
                }
            },
        );
        // Prune any node unmounted as part of an ancestor removal.
        next.nodes.retain(|id, _| turn.is_live(*id));
        changed.retain(|id| next.nodes.contains_key(id));
        // Drop entries that lost `semanticTag="time"` (or were never a `<time>` element).
        let mut cleared = Vec::new();
        for &id in &changed {
            if next.nodes.get(&id).is_some_and(|e| !e.is_time) {
                cleared.push(id);
            }
        }
        let mut mutated = false;
        for id in cleared {
            if let Some(old) = next.nodes.remove(&id) {
                if old.reserve.is_some() {
                    turn.set_text_reservation(id, None)?;
                    mutated = true;
                }
            }
            changed.remove(&id);
        }
        let ctx_key = context.key();
        let due_ids: Vec<_> = next
            .nodes
            .iter()
            .filter_map(|(&id, live)| {
                (changed.contains(&id)
                    || live.context != ctx_key
                    || live.due.is_some_and(|due| due <= now_ms))
                .then_some(id)
            })
            .collect();
        let now = context.epoch_at_zero + now_ms;
        for id in due_ids {
            let live = next.nodes.get_mut(&id).unwrap();
            live.context.clone_from(&ctx_key);
            let mut next_text = None;
            if let Some(datetime) = live.datetime.filter(|dt| instant(*dt)) {
                let format = live.format.as_deref().unwrap_or("date-medium");
                let shown_now = if format == "relative" {
                    datetime - f64_ceil((datetime - now) / 60_000.0) * 60_000.0
                } else {
                    now
                };
                let request = TimeRequest {
                    datetime,
                    now: shown_now,
                    format,
                    locale: &context.locale,
                    time_zone: &context.time_zone,
                    utc_offset: context.utc_offset,
                };
                if let Some(text) = english(&request) {
                    let key = format!(
                        "{datetime}/{}/{}/{}/{}/{}",
                        request.format,
                        request.locale,
                        request.time_zone,
                        request.utc_offset,
                        context.epoch_at_zero
                    );
                    let reset = !live.reservation_key.starts_with(&format!("{key}/"));
                    if reset {
                        live.duration_shape = duration_shape(&request);
                    }
                    if format == "timer" {
                        live.duration_shape = live.duration_shape.max(duration_shape(&request));
                    }
                    let key = format!("{key}/{}", live.duration_shape);
                    if key != live.reservation_key {
                        let reserve = reservation(&request);
                        if live.reserve.as_deref() != Some(reserve.as_str()) {
                            turn.set_text_reservation(id, Some(&reserve))?;
                            live.reserve = Some(reserve);
                            mutated = true;
                        }
                        live.reservation_key = key;
                    }
                    live.due = match request.format {
                        "relative" => Some(now_ms + relative_delay(datetime, now)),
                        "timer" | "countdown"
                            if request.format != "countdown" || datetime > now =>
                        {
                            Some(now_ms + 1000.0 - f64_rem_euclid(now - datetime, 1000.0))
                        }
                        _ => None,
                    };
                    next_text = Some(text);
                }
            }
            if next_text.is_none() {
                live.due = None;
                live.reservation_key.clear();
                if live.reserve.take().is_some() {
                    turn.set_text_reservation(id, None)?;
                    mutated = true;
                }
            }
            if live.text != next_text {
                match &next_text {
                    Some(text) => {
                        turn.text_present(id, true)?;
                        turn.set_text(id, text)?;
                        if names.role(id).is_some() {
                            names.show(id, true)?;
                        }
                    }
                    None => {
                        turn.set_text(id, "")?;
                        turn.text_present(id, false)?;
                        if names.role(id).is_some() {
                            names.show(id, false)?;
                        }
                    }
                }
                live.text = next_text;
                mutated = true;
            }
        }
        Ok((next, mutated))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_time_wraps_tiny_negative_wall_to_midnight_not_noon() {
        let req = TimeRequest {
            datetime: 0.0,
            now: 0.0,
            format: "time-short",
            locale: "en-US",
            time_zone: "UTC",
            utc_offset: -1e-15,
        };
        assert_eq!(english(&req).as_deref(), Some("12:00 AM"));
        let med = TimeRequest {
            format: "time-medium",
            ..req
        };
        assert_eq!(english(&med).as_deref(), Some("12:00:00 AM"));
    }
}
