use super::parse::Json;
use crate::actionability::group_owner_actionability;
use crate::session::PlaytestSession;
use crate::types::{
    AdvanceOutcome, ErrorPhase, FactValue, LookFilter, Observation, ObserveMask,
    OwnerActionability, PlaytestAdapter, PlaytestError, StopReason, MAX_LOOK_OWNERS_REPORTED,
};
use exact_game_core::{Game, Owner, ViewId};
use std::fmt::Write as _;

pub(super) fn encode_advance_with_observe<G: Game, A: PlaytestAdapter<G>>(
    session: &mut PlaytestSession<G, A>,
    out: &AdvanceOutcome,
    inline: Option<(ObserveMask, ViewId)>,
) -> String {
    let mut s = format!(
        "{{\"start_tick\":\"{}\",\"end_tick\":\"{}\",\"ticks_run\":{},\"world_hash\":\"0x{:016x}\",\"stopped_by\":{}",
        out.start_tick.0,
        out.end_tick.0,
        out.ticks_run,
        out.world_hash,
        encode_stop_reason(&out.stopped_by)
    );
    if let Some((mask, view)) = inline {
        let obs = session.observe(mask, &LookFilter::default(), view);
        let _ = write!(s, ",\"observation\":{}", encode_observation(&obs));
    }
    s.push('}');
    s
}

pub(super) fn format_ok(id: Option<&str>, tick: u64, data: &str) -> String {
    let mut s = String::from("{\"ok\":true");
    if let Some(id) = id {
        let _ = write!(s, ",\"id\":{id}");
    }
    let _ = write!(s, ",\"tick\":\"{tick}\",\"data\":{data}}}");
    s
}

pub(super) fn format_error(
    id: Option<&str>,
    tick: u64,
    err: &PlaytestError,
    phase: ErrorPhase,
    may_have_applied: bool,
    failed_step: Option<usize>,
) -> String {
    let mut s = String::from("{\"ok\":false");
    if let Some(id) = id {
        let _ = write!(s, ",\"id\":{id}");
    }
    let _ = write!(
        s,
        ",\"tick\":\"{tick}\",\"refused\":{},\"phase\":{},\"may_have_applied\":{may_have_applied}",
        quote(err.code()),
        quote(phase.as_str())
    );
    if let Some(step) = failed_step {
        let _ = write!(s, ",\"failed_step\":{step}");
    }
    let _ = write!(s, ",\"message\":{}}}", quote(&err.to_string()));
    s
}

pub(super) fn encode_json_scalar(v: &Json) -> String {
    match v {
        Json::Null => "null".into(),
        Json::Bool(b) => b.to_string(),
        Json::Int(n) => n.to_string(),
        Json::Float(f) => f.to_string(),
        Json::Str(s) => quote(s),
        _ => "null".into(),
    }
}

fn encode_stop_reason(r: &StopReason) -> String {
    match r {
        StopReason::CompletedSteps => "\"completed_steps\"".into(),
        StopReason::Paused => "\"paused\"".into(),
        StopReason::PausedBecame(b) => format!("{{\"paused_became\":{b}}}"),
        StopReason::Event { name, tick } => {
            format!("{{\"event\":{},\"tick\":\"{}\"}}", quote(name), tick.0)
        }
        StopReason::FactChanged { key, before, after } => format!(
            "{{\"fact_changed\":{},\"before\":{},\"after\":{}}}",
            quote(key),
            before.as_ref().map_or("null".into(), encode_fact),
            after.as_ref().map_or("null".into(), encode_fact)
        ),
        StopReason::FactThreshold { key, value } => format!(
            "{{\"fact_threshold\":{},\"value\":{}}}",
            quote(key),
            encode_fact(value)
        ),
        StopReason::BudgetReached { max_ticks } => {
            format!("{{\"budget_reached\":{max_ticks}}}")
        }
    }
}

fn encode_fact(v: &FactValue) -> String {
    match v {
        FactValue::Bool(b) => b.to_string(),
        FactValue::Int(n) => n.to_string(),
        FactValue::Milli(m) => format!("{{\"milli\":{m}}}"),
        FactValue::Text(s) => quote(s),
    }
}

pub(super) fn encode_observation(obs: &Observation) -> String {
    let mut s = format!(
        "{{\"tick\":\"{}\",\"paused\":{},\"world_hash\":\"0x{:016x}\",\"total_ticks_run\":{},\"dropped_events\":{}",
        obs.tick.0, obs.paused, obs.world_hash, obs.total_ticks_run, obs.dropped_events
    );
    s.push_str(",\"held_actions\":[");
    for (i, (p, a)) in obs.held_actions.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        let _ = write!(s, "[{p},{}]", quote(a));
    }
    s.push_str("],\"active_gestures\":[");
    for (i, (p, g)) in obs.active_gestures.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        let _ = write!(s, "[{p},{}]", quote(g));
    }
    s.push_str("],\"active_pointers\":[");
    for (i, (p, v)) in obs.active_pointers.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        let _ = write!(s, "[{p},{v}]");
    }
    s.push_str("],\"checkpoints\":[");
    for (i, c) in obs.checkpoints.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&quote(c));
    }
    s.push(']');
    if let Some(ref facts) = obs.facts {
        s.push_str(",\"facts\":{");
        for (i, (k, v)) in facts.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            let _ = write!(s, "{}:{}", quote(k), encode_fact(v));
        }
        s.push('}');
    }
    if let Some(ref d) = obs.facts_delta {
        let since = d
            .since_tick
            .map_or("null".into(), |t| format!("\"{}\"", t.0));
        let _ = write!(s, ",\"facts_delta\":{{\"since_tick\":{since},\"added\":{{");
        for (i, (k, v)) in d.added.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            let _ = write!(s, "{}:{}", quote(k), encode_fact(v));
        }
        s.push_str("},\"changed\":{");
        for (i, (k, old, new)) in d.changed.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            let _ = write!(
                s,
                "{}:[{},{}]",
                quote(k),
                encode_fact(old),
                encode_fact(new)
            );
        }
        s.push_str("},\"removed\":[");
        for (i, k) in d.removed.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&quote(k));
        }
        s.push_str("]}");
    }
    if let Some(ref events) = obs.events {
        s.push_str(",\"events\":[");
        for (i, (t, name)) in events.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            let _ = write!(s, "[\"{}\",{}]", t.0, quote(name));
        }
        s.push(']');
    }
    if let Some(ref looks) = obs.looks {
        let (owners, truncated) = group_owner_actionability(looks, MAX_LOOK_OWNERS_REPORTED);
        let _ = write!(
            s,
            ",\"looks\":{{\"view_size_px\":[{},{}],\"seen_count\":{},\"rejected_count\":{},\"owners\":[",
            looks.view_size_px[0],
            looks.view_size_px[1],
            looks.seen.len(),
            looks.rejected.len()
        );
        for (i, entry) in owners.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            encode_owner_actionability(&mut s, entry);
        }
        let _ = write!(s, "],\"owners_truncated\":{truncated}}}");
    }
    if let Some(audio) = obs.audio {
        let _ = write!(
            s,
            ",\"audio\":{{\"peak_dbfs\":{:.3},\"rms_dbfs\":{:.3},\"clipped_samples\":{},\"silent\":{}}}",
            audio.peak_dbfs, audio.rms_dbfs, audio.clipped_samples, audio.silent
        );
    }
    if let Some(ref png) = obs.screenshot_png {
        let _ = write!(s, ",\"screenshot_hex\":{}", quote(&hex_encode(png)));
    }
    s.push('}');
    s
}

pub(super) fn encode_owner(owner: &Owner) -> String {
    let label = match owner {
        Owner::Entity(e) => format!("entity:{}:{}", e.index, e.generation),
        Owner::Instance { scope, key } => {
            format!("instance:{}:{}:{}", scope.0, scope.1, hex_encode(key))
        }
    };
    quote(&label)
}

fn encode_owner_actionability(out: &mut String, entry: &OwnerActionability) {
    let label = match &entry.owner {
        Owner::Entity(e) => format!("entity:{}:{}", e.index, e.generation),
        Owner::Instance { scope, key } => {
            format!("instance:{}:{}:{}", scope.0, scope.1, hex_encode(key))
        }
    };
    let _ = write!(out, "{{\"owner\":{}", quote(&label));
    if let Owner::Entity(e) = &entry.owner {
        let _ = write!(out, ",\"entity\":[{},{}]", e.index, e.generation);
    }
    let _ = write!(
        out,
        ",\"rect_px\":[{:.3},{:.3},{:.3},{:.3}],\"actionable\":{},\"action_point_px\":",
        entry.rect_px[0], entry.rect_px[1], entry.rect_px[2], entry.rect_px[3], entry.actionable
    );
    if let Some(pt) = entry.action_point_px {
        let _ = write!(out, "[{:.3},{:.3}]", pt[0], pt[1]);
    } else {
        out.push_str("null");
    }
    let _ = write!(
        out,
        ",\"occlusion_checked\":{},\"occluded\":{}}}",
        entry.occlusion_checked, entry.occluded
    );
}

/// Escapes `"`, `\`, and ALL ASCII control characters `0x00..=0x1F` so JSONL framing never breaks.
pub(super) fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(super) fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}
