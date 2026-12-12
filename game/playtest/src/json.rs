mod encode;
mod parse;

use self::encode::{
    encode_advance_with_observe, encode_json_scalar, encode_observation, encode_owner,
    format_error, format_ok, hex_encode, quote,
};
use self::parse::{
    hex_decode, opt_u64, parse_filter, parse_inline_observe_spec, parse_mask, parse_owner,
    parse_phase, parse_point, parse_stop, req, Json, Parser,
};
use crate::session::PlaytestSession;
use crate::types::{ErrorPhase, LookFilter, PlaytestAdapter, PlaytestError, MAX_JSON_LINE_BYTES};
use exact_game_core::{Game, Player, ViewId};
use exact_game_data::OrderedMap;
use std::fmt::Write as _;

/// Handles one inbound JSONL command line, returning a single escaped JSON response line.
/// Never panics; enforces `MAX_JSON_LINE_BYTES` on inbound requests only.
pub fn handle_json_line<G: Game, A: PlaytestAdapter<G>>(
    session: &mut PlaytestSession<G, A>,
    line: &str,
) -> String {
    if line.len() > MAX_JSON_LINE_BYTES {
        let err = PlaytestError::LineTooLarge {
            bytes: line.len(),
            limit: MAX_JSON_LINE_BYTES,
        };
        return format_error(None, session.tick().0, &err, ErrorPhase::Parse, false, None);
    }
    let val = match Parser::parse(line) {
        Ok(v) => v,
        Err(e) => {
            return format_error(None, session.tick().0, &e, ErrorPhase::Parse, false, None);
        }
    };
    let obj = match val.as_obj() {
        Ok(o) => o,
        Err(e) => {
            return format_error(None, session.tick().0, &e, ErrorPhase::Parse, false, None);
        }
    };
    let id = obj.get(&"id".to_string()).map(encode_json_scalar);
    let mut mutated = false;
    let mut failed_step = None;
    match dispatch_obj(session, obj, &mut mutated, &mut failed_step) {
        Ok(data_json) => format_ok(id.as_deref(), session.tick().0, &data_json),
        Err(e) => {
            let (phase, may_have_applied) = if mutated {
                (ErrorPhase::Execute, true)
            } else {
                (e.default_phase(), false)
            };
            format_error(
                id.as_deref(),
                session.tick().0,
                &e,
                phase,
                may_have_applied,
                failed_step,
            )
        }
    }
}

fn dispatch_obj<G: Game, A: PlaytestAdapter<G>>(
    session: &mut PlaytestSession<G, A>,
    obj: &OrderedMap<String, Json>,
    mutated: &mut bool,
    failed_step: &mut Option<usize>,
) -> Result<String, PlaytestError> {
    let op = obj
        .get(&"op".to_string())
        .ok_or_else(|| PlaytestError::InvalidJson("missing 'op'".into()))?
        .as_str("op")?;
    match op {
        "observe" => {
            let mask = parse_mask(obj.get(&"mask".to_string()))?;
            let view = ViewId(opt_u64(obj, "view", 0)? as u32);
            let filter = parse_filter(obj.get(&"filter".to_string()))?;
            if mask.is_destructive() {
                *mutated = true;
            }
            let obs = session.observe(mask, &filter, view);
            Ok(encode_observation(&obs))
        }
        "step" => {
            let ticks = req(obj, "ticks")?.as_u64("ticks")?;
            let inline = parse_inline_observe_spec(obj)?;
            let out = session.step(ticks)?;
            *mutated = true;
            Ok(encode_advance_with_observe(session, &out, inline))
        }
        "run_until" => {
            let stop = parse_stop(req(obj, "stop")?)?;
            let max_ticks = opt_u64(obj, "max_ticks", session.max_step_budget())?;
            let inline = parse_inline_observe_spec(obj)?;
            let out = session.run_until(&stop, max_ticks)?;
            *mutated = true;
            Ok(encode_advance_with_observe(session, &out, inline))
        }
        "input" => dispatch_input(session, obj, mutated),
        "checkpoint" => {
            let name = req(obj, "name")?.as_str("name")?;
            let tick = session.save_checkpoint(name)?;
            *mutated = true;
            Ok(format!(
                "{{\"checkpoint\":{},\"saved_at\":\"{}\"}}",
                quote(name),
                tick.0
            ))
        }
        "restore" => {
            let name = req(obj, "name")?.as_str("name")?;
            let tick = session.restore_checkpoint(name)?;
            *mutated = true;
            Ok(format!(
                "{{\"checkpoint\":{},\"restored_at\":\"{}\"}}",
                quote(name),
                tick.0
            ))
        }
        "export_drive" => {
            let bytes = session.export_drive_bytes()?;
            Ok(format!(
                "{{\"drive_hex\":{},\"bytes\":{}}}",
                quote(&hex_encode(&bytes)),
                bytes.len()
            ))
        }
        "export_save" => {
            let bytes = session.save_bytes();
            Ok(format!(
                "{{\"save_b64\":{},\"bytes\":{},\"world_hash\":\"{:#018x}\"}}",
                quote(&crate::stdio::base64_encode(&bytes)),
                bytes.len(),
                session.world_hash()
            ))
        }
        "export_capsule" => {
            let bytes = session.export_capsule_bytes()?;
            Ok(format!(
                "{{\"capsule_b64\":{},\"bytes\":{}}}",
                quote(&crate::stdio::base64_encode(&bytes)),
                bytes.len()
            ))
        }
        "replay_capsule" => {
            let b64 = req(obj, "capsule_b64")?.as_str("capsule_b64")?;
            let bytes = crate::stdio::base64_decode(b64)?;
            let key = "baseline_capsule_b64";
            let report = match obj.get(&key.to_string()) {
                Some(value) => {
                    let baseline = crate::stdio::base64_decode(value.as_str(key)?)?;
                    session.compare_capsule_bytes(&baseline, &bytes)?
                }
                None => session.replay_capsule_bytes(&bytes)?,
            };
            let baseline = report
                .baseline_hash
                .map_or_else(String::new, |h| format!(",\"baseline_hash\":\"{h:#018x}\""));
            let div = report
                .first_divergence_tick
                .map_or_else(|| "null".into(), |t| format!("\"{t}\""));
            let detail = report
                .detail
                .as_deref()
                .map_or_else(|| "null".into(), quote);
            Ok(format!(
                "{{\"matched\":{},\"end_tick\":\"{}\",\"final_hash\":\"{:#018x}\"{baseline},\"first_divergence_tick\":{div},\"detail\":{detail}}}",
                report.matched, report.end_tick, report.final_hash
            ))
        }
        "verify_held_save" => {
            let b64 = req(obj, "save_b64")?.as_str("save_b64")?;
            let held = crate::stdio::base64_decode(b64)?;
            let ticks = opt_u64(obj, "ticks", 0)?;
            let mut actions = Vec::new();
            if let Some(arr) = obj.get(&"actions".to_string()) {
                for item in arr.as_arr("actions")? {
                    actions.push(item.as_str("actions[]")?.to_string());
                }
            }
            let baseline = match obj.get(&"baseline_save_b64".to_string()) {
                Some(v) if !matches!(v, Json::Null) => {
                    Some(crate::stdio::base64_decode(v.as_str("baseline_save_b64")?)?)
                }
                _ => None,
            };
            let report = session.verify_held_save(&held, ticks, &actions, baseline.as_deref())?;
            let refusal = match &report.refusal {
                Some(r) => quote(r),
                None => "null".to_string(),
            };
            let matched = match report.world_hash_matched {
                Some(b) => b.to_string(),
                None => "null".to_string(),
            };
            let diff = match &report.first_difference {
                Some(d) => quote(d),
                None => "null".to_string(),
            };
            Ok(format!(
                "{{\"outcome\":{},\"refusal\":{},\"end_tick\":\"{}\",\"world_hash\":\"{:#018x}\",\"identity_changed\":{},\"world_hash_matched\":{},\"first_difference\":{},\"candidate_save_b64\":{}}}",
                quote(report.outcome.as_str()),
                refusal,
                report.end_tick,
                report.world_hash,
                report.identity_changed,
                matched,
                diff,
                quote(&crate::stdio::base64_encode(&report.candidate_save))
            ))
        }
        "pick_pixel" => {
            let x = req(obj, "x")?.as_u64("x")? as u32;
            let y = req(obj, "y")?.as_u64("y")? as u32;
            let view = ViewId(opt_u64(obj, "view", 0)? as u32);
            let report = session.pick_pixel(x, y, view)?;
            let id = match report.id {
                Some(v) => v.to_string(),
                None => "null".to_string(),
            };
            let owner = match &report.owner {
                Some(o) => encode_owner(o),
                None => "null".to_string(),
            };
            let producer = match &report.producer {
                Some(p) => quote(p),
                None => "null".to_string(),
            };
            let opaque = match report.opaque {
                Some(b) => b.to_string(),
                None => "null".to_string(),
            };
            Ok(format!(
                "{{\"x\":{},\"y\":{},\"id\":{},\"owner\":{},\"producer\":{},\"opaque\":{}}}",
                report.x, report.y, id, owner, producer, opaque
            ))
        }
        "batch" => {
            let steps = req(obj, "steps")?.as_arr("steps")?;
            let stop_on_error = obj
                .get(&"stop_on_error".to_string())
                .map(|v| v.as_bool("stop_on_error"))
                .transpose()?
                .unwrap_or(true);
            let inline = parse_inline_observe_spec(obj)?;
            let mut step_objs = Vec::with_capacity(steps.len());
            for step in steps {
                step_objs.push(step.as_obj()?);
            }
            let mut results = Vec::with_capacity(step_objs.len());
            for (idx, s_obj) in step_objs.into_iter().enumerate() {
                let mut step_mutated = false;
                let mut nested_failed = None;
                match dispatch_obj(session, s_obj, &mut step_mutated, &mut nested_failed) {
                    Ok(data) => {
                        if step_mutated {
                            *mutated = true;
                        }
                        results.push(format!("{{\"ok\":true,\"data\":{data}}}"));
                    }
                    Err(e) => {
                        if step_mutated {
                            *mutated = true;
                        }
                        if stop_on_error {
                            *failed_step = Some(idx);
                            return Err(e);
                        }
                        let (phase, may) = if step_mutated {
                            (ErrorPhase::Execute, true)
                        } else {
                            (e.default_phase(), false)
                        };
                        results.push(format!(
                            "{{\"ok\":false,\"refused\":{},\"phase\":{},\"may_have_applied\":{may},\"message\":{}}}",
                            quote(e.code()),
                            quote(phase.as_str()),
                            quote(&e.to_string())
                        ));
                    }
                }
            }
            let obs_tail = inline.map(|(mask, view)| {
                if mask.is_destructive() {
                    *mutated = true;
                }
                encode_observation(&session.observe(mask, &LookFilter::default(), view))
            });
            let mut out = format!("{{\"results\":[{}]", results.join(","));
            if let Some(obs) = obs_tail {
                let _ = write!(out, ",\"observation\":{obs}");
            }
            out.push('}');
            Ok(out)
        }
        other => Err(PlaytestError::InvalidJson(format!("unknown op '{other}'"))),
    }
}

fn dispatch_input<G: Game, A: PlaytestAdapter<G>>(
    session: &mut PlaytestSession<G, A>,
    obj: &OrderedMap<String, Json>,
    mutated: &mut bool,
) -> Result<String, PlaytestError> {
    let kind = req(obj, "kind")?.as_str("kind")?;
    let p_raw = opt_u64(obj, "player", 0)?;
    let player = Player(
        u8::try_from(p_raw)
            .map_err(|_| PlaytestError::InvalidJson(format!("player {p_raw} out of u8 range")))?,
    );
    let gesture_id = obj
        .get(&"gesture_id".to_string())
        .map(|v| v.as_str("gesture_id"))
        .transpose()?;
    match kind {
        "press" => {
            let action = req(obj, "action")?.as_str("action")?;
            session.press_leased(player, action, gesture_id)?;
            *mutated = true;
            Ok("{\"accepted\":true}".into())
        }
        "release" => {
            let action = req(obj, "action")?.as_str("action")?;
            session.release_leased(player, action, gesture_id)?;
            *mutated = true;
            Ok("{\"accepted\":true}".into())
        }
        "release_all" => {
            let n = session.release_all_leased(player, gesture_id)?;
            *mutated = true;
            Ok(format!("{{\"released\":{n}}}"))
        }
        "reset_input" => {
            let out = session.reset_input(player)?;
            *mutated = true;
            let retired = out
                .retired_gesture
                .as_deref()
                .map_or_else(|| "null".to_string(), quote);
            Ok(format!(
                "{{\"canceled_pointers\":{},\"released_actions\":{},\"retired_gesture\":{retired}}}",
                out.canceled_pointers, out.released_actions
            ))
        }
        "tap" => {
            let action = req(obj, "action")?.as_str("action")?;
            let hold = opt_u64(obj, "hold_ticks", 1)?;
            session.tap_leased(player, action, hold, gesture_id)?;
            *mutated = true;
            Ok("{\"accepted\":true}".into())
        }
        "axis" => {
            let name = req(obj, "name")?.as_str("name")?;
            let arr = req(obj, "value")?.as_arr("value")?;
            if arr.len() != 2 {
                return Err(PlaytestError::InvalidJson(
                    "axis value must be a 2-element array [x, y]".into(),
                ));
            }
            session.axis_leased(
                player,
                name,
                [arr[0].as_f32("value[0]")?, arr[1].as_f32("value[1]")?],
                gesture_id,
            )?;
            *mutated = true;
            Ok("{\"accepted\":true}".into())
        }
        "pointer" => {
            let phase = parse_phase(req(obj, "phase")?.as_str("phase")?)?;
            let x = req(obj, "x")?.as_f32("x")?;
            let y = req(obj, "y")?.as_f32("y")?;
            let view = ViewId(opt_u64(obj, "view", 0)? as u32);
            let w = opt_u64(obj, "view_width", 1280)? as u32;
            let h = opt_u64(obj, "view_height", 720)? as u32;
            let scale = obj
                .get(&"scale".to_string())
                .map(|v| v.as_f32("scale"))
                .transpose()?
                .unwrap_or(1.0);
            session.pointer_leased(player, view, phase, x, y, [w, h], scale, gesture_id)?;
            *mutated = true;
            Ok("{\"accepted\":true}".into())
        }
        "drag" => {
            let from = parse_point(req(obj, "from")?, "from")?;
            let to = parse_point(req(obj, "to")?, "to")?;
            let steps = opt_u64(obj, "steps", 1)?;
            let view = ViewId(opt_u64(obj, "view", 0)? as u32);
            let w = opt_u64(obj, "view_width", 1280)? as u32;
            let h = opt_u64(obj, "view_height", 720)? as u32;
            let scale = obj
                .get(&"scale".to_string())
                .map(|v| v.as_f32("scale"))
                .transpose()?
                .unwrap_or(1.0);
            session.drag_leased(player, view, from, to, steps, [w, h], scale, gesture_id)?;
            *mutated = true;
            Ok("{\"accepted\":true}".into())
        }
        "flick" => {
            let from = parse_point(req(obj, "from")?, "from")?;
            let to_opt = obj
                .get(&"to".to_string())
                .map(|v| parse_point(v, "to"))
                .transpose()?;
            let vel_opt = obj
                .get(&"velocity_px_s".to_string())
                .map(|v| parse_point(v, "velocity_px_s"))
                .transpose()?;
            let steps_opt = obj
                .get(&"steps".to_string())
                .map(|v| v.as_u64("steps"))
                .transpose()?;
            let dur_opt = obj
                .get(&"duration_ms".to_string())
                .map(|v| v.as_f32("duration_ms").map(f64::from))
                .transpose()?;
            let tick_hz = obj
                .get(&"tick_hz".to_string())
                .map(|v| v.as_f32("tick_hz").map(f64::from))
                .transpose()?
                .unwrap_or(60.0);
            let release = obj
                .get(&"release".to_string())
                .map(|v| v.as_bool("release"))
                .transpose()?
                .unwrap_or(true);
            let (to, steps) = crate::gestures::resolve_flick_params(
                from, to_opt, vel_opt, steps_opt, dur_opt, tick_hz,
            )?;
            let view = ViewId(opt_u64(obj, "view", 0)? as u32);
            let w = opt_u64(obj, "view_width", 1280)? as u32;
            let h = opt_u64(obj, "view_height", 720)? as u32;
            let scale = obj
                .get(&"scale".to_string())
                .map(|v| v.as_f32("scale"))
                .transpose()?
                .unwrap_or(1.0);
            session.flick_leased(
                player,
                view,
                from,
                to,
                steps,
                release,
                [w, h],
                scale,
                gesture_id,
            )?;
            *mutated = true;
            Ok(format!(
                "{{\"accepted\":true,\"steps\":{steps},\"to\":[{:.3},{:.3}]}}",
                to[0], to[1]
            ))
        }
        "detent_drag" => {
            let from = parse_point(req(obj, "from")?, "from")?;
            let to = parse_point(req(obj, "to")?, "to")?;
            let steps = opt_u64(obj, "steps", 4)?;
            let hold_ticks = opt_u64(obj, "hold_ticks", 0)?;
            let release = obj
                .get(&"release".to_string())
                .map(|v| v.as_bool("release"))
                .transpose()?
                .unwrap_or(true);
            let view = ViewId(opt_u64(obj, "view", 0)? as u32);
            let w = opt_u64(obj, "view_width", 1280)? as u32;
            let h = opt_u64(obj, "view_height", 720)? as u32;
            let scale = obj
                .get(&"scale".to_string())
                .map(|v| v.as_f32("scale"))
                .transpose()?
                .unwrap_or(1.0);
            session.detent_drag_leased(
                player,
                view,
                from,
                to,
                steps,
                hold_ticks,
                release,
                [w, h],
                scale,
                gesture_id,
            )?;
            *mutated = true;
            Ok("{\"accepted\":true}".into())
        }
        "longpress" => {
            let hold_ticks = opt_u64(obj, "hold_ticks", 24)?;
            let release = obj
                .get(&"release".to_string())
                .map(|v| v.as_bool("release"))
                .transpose()?
                .unwrap_or(true);
            let view = ViewId(opt_u64(obj, "view", 0)? as u32);
            if let Some(ent) = obj.get(&"entity".to_string()) {
                let owner = parse_owner(ent)?;
                let pt = session.longpress_owner_leased(
                    player, &owner, view, hold_ticks, release, gesture_id,
                )?;
                *mutated = true;
                Ok(format!("{{\"at\":[{:.3},{:.3}]}}", pt[0], pt[1]))
            } else {
                let at = parse_point(req(obj, "at")?, "at")?;
                let w = opt_u64(obj, "view_width", 1280)? as u32;
                let h = opt_u64(obj, "view_height", 720)? as u32;
                let scale = obj
                    .get(&"scale".to_string())
                    .map(|v| v.as_f32("scale"))
                    .transpose()?
                    .unwrap_or(1.0);
                session.longpress_leased(
                    player,
                    view,
                    at,
                    hold_ticks,
                    release,
                    [w, h],
                    scale,
                    gesture_id,
                )?;
                *mutated = true;
                Ok(format!("{{\"at\":[{:.3},{:.3}]}}", at[0], at[1]))
            }
        }
        "click_owner" => {
            let owner = parse_owner(req(obj, "entity")?)?;
            let view = ViewId(opt_u64(obj, "view", 0)? as u32);
            let hold = opt_u64(obj, "hold_ticks", 1)?;
            let pt = session.click_owner_leased(player, &owner, view, hold, gesture_id)?;
            *mutated = true;
            Ok(format!("{{\"clicked\":[{:.3},{:.3}]}}", pt[0], pt[1]))
        }
        "message" => {
            let topic = req(obj, "topic")?.as_str("topic")?;
            let hex = req(obj, "payload_hex")?.as_str("payload_hex")?;
            let bytes = hex_decode(hex)?;
            session.message_leased(player, topic, bytes, gesture_id)?;
            *mutated = true;
            Ok("{\"accepted\":true}".into())
        }
        other => Err(PlaytestError::InvalidJson(format!(
            "unknown input kind '{other}'"
        ))),
    }
}
