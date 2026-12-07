//! Synchronous polled live module substitutes (`plan.modules` rows with `live = true`,
//! `send = false`, and `"poll"` in their substitute JSON). Allocated only for plans that
//! declare a live module, so products without modules pay zero bytes.
use super::{zero, Due, Plan, TypeKind, TypesId, Value};
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

pub struct Entry {
    pub resource: usize,
    pub ty: TypesId,
    pub period: f64,
    pub next_ms: f64,
    pub seq: u64,
    pub marker: Option<f64>,
    pub value: Value,
}

#[derive(Default)]
pub struct Samples {
    pub entries: Vec<Entry>,
}

fn find_number(json: &str, key: &str) -> Option<f64> {
    let mut rest = json;
    while let Some(pos) = rest.find(key) {
        let after = rest[pos + key.len()..].trim_start();
        if let Some(after) = after.strip_prefix(':') {
            let trimmed = after.trim_start();
            let end = trimmed
                .find(|c: char| !matches!(c, '0'..='9' | '.' | '-' | '+' | 'e' | 'E'))
                .unwrap_or(trimmed.len());
            if let Ok(v) = trimmed[..end].parse::<f64>() {
                if v.is_finite() {
                    return Some(v);
                }
            }
        }
        rest = &rest[pos + key.len()..];
    }
    None
}

fn section<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let pos = json.find(key)?;
    let after = json[pos + key.len()..]
        .trim_start()
        .strip_prefix(':')?
        .trim_start();
    let after = after.strip_prefix('{')?;
    let mut depth = 1usize;
    for (i, b) in after.bytes().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&after[..i]);
                }
            }
            _ => {}
        }
    }
    None
}

fn build_value(
    plan: &Plan,
    ty: TypesId,
    timestamp: f64,
    marker: Option<f64>,
    seq: u64,
) -> Option<Value> {
    let record = plan.type_(ty);
    if record.kind != TypeKind::Record {
        return None;
    }
    let fields = record
        .fields
        .iter()
        .map(|index| {
            let field = plan.field(index);
            let value = match plan.str(field.name) {
                "timestamp" => Value::Number(timestamp),
                "marker" => Value::Number(marker.unwrap_or(0.)),
                "sequence" => Value::Number(seq as f64),
                "dropped" => Value::Number(0.),
                "interrupted" => Value::Bool(false),
                "samples" => Value::list(Vec::new()),
                _ => zero(plan, field.ty)?,
            };
            value.conforms(plan, field.ty).then_some(value)
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Value::record(fields))
}

fn beat_after(nominal: f64, period: f64, cutoff: f64) -> f64 {
    let mut next = nominal + period;
    if next <= cutoff {
        let steps = ((cutoff - nominal) / period) as u64 + 1;
        next = nominal + (steps as f64) * period;
        while next - period > cutoff && next - period > nominal {
            next -= period;
        }
        while next <= cutoff {
            next += period;
        }
    }
    next
}

pub(super) fn from_module(plan: &Plan, resource: usize, ty: TypesId, sub: &str) -> Option<Entry> {
    let poll = section(sub, "\"poll\"")?;
    let period = find_number(poll, "\"default\"").filter(|&p| p > 0.0)?;
    let default = section(sub, "\"default\"");
    let ts = default
        .and_then(|d| find_number(d, "\"timestamp\""))
        .unwrap_or(0.0);
    let marker = default.and_then(|d| find_number(d, "\"marker\""));
    let value = build_value(plan, ty, ts, marker, 0)?;
    Some(Entry {
        resource,
        ty,
        period,
        next_ms: period,
        seq: 0,
        marker,
        value,
    })
}

impl Samples {
    pub fn value(&self, resource: usize) -> Option<&Value> {
        self.entries
            .iter()
            .find(|e| e.resource == resource)
            .map(|e| &e.value)
    }

    pub fn due(&self) -> Option<(f64, Due)> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.next_ms.is_finite())
            .map(|(i, e)| (e.next_ms, Due::Poll(i)))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
    }

    pub fn step(
        &mut self,
        index: usize,
        plan: &Plan,
        now_ms: f64,
        nominal: f64,
        live: bool,
        cutoff: f64,
    ) -> Option<usize> {
        let entry = self.entries.get_mut(index)?;
        entry.seq += 1;
        entry.value = build_value(plan, entry.ty, now_ms, entry.marker, entry.seq)?;
        entry.next_ms = if live {
            beat_after(nominal, entry.period, now_ms.max(cutoff))
        } else {
            nominal + entry.period
        };
        Some(entry.resource)
    }

    pub fn reschedule_live(&mut self, index: usize, nominal: f64, done: f64, cutoff: f64) {
        if let Some(entry) = self.entries.get_mut(index) {
            entry.next_ms = beat_after(nominal, entry.period, done.max(cutoff));
        }
    }
}
