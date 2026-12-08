use crate::actionability::group_owner_actionability;
use crate::session::PlaytestSession;
use crate::types::{
    AdvanceOutcome, Cmp, ErrorPhase, FactValue, LookFilter, Observation, ObserveMask,
    OwnerActionability, PlaytestAdapter, PlaytestError, StopOn, StopReason, MAX_JSON_DEPTH,
    MAX_JSON_LINE_BYTES, MAX_LOOK_OWNERS_REPORTED,
};
use exact_game_core::{Entity, Game, Owner, Player, PointerPhase, ViewId};
use exact_game_data::OrderedMap;
use std::fmt::Write as _;

enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(OrderedMap<String, Json>),
}

impl Json {
    fn as_obj(&self) -> Result<&OrderedMap<String, Json>, PlaytestError> {
        match self {
            Self::Obj(m) => Ok(m),
            _ => Err(PlaytestError::InvalidJson("expected JSON object".into())),
        }
    }

    fn as_str(&self, field: &str) -> Result<&str, PlaytestError> {
        match self {
            Self::Str(s) => Ok(s),
            _ => Err(PlaytestError::InvalidJson(format!(
                "{field} must be a string"
            ))),
        }
    }

    fn as_u64(&self, field: &str) -> Result<u64, PlaytestError> {
        match self {
            Self::Int(n) if *n >= 0 => Ok(*n as u64),
            _ => Err(PlaytestError::InvalidJson(format!(
                "{field} must be a non-negative integer"
            ))),
        }
    }

    fn as_i64(&self, field: &str) -> Result<i64, PlaytestError> {
        match self {
            Self::Int(n) => Ok(*n),
            _ => Err(PlaytestError::InvalidJson(format!(
                "{field} must be an integer"
            ))),
        }
    }

    fn as_f32(&self, field: &str) -> Result<f32, PlaytestError> {
        match self {
            Self::Int(n) => Ok(*n as f32),
            Self::Float(f) if f.is_finite() => Ok(*f as f32),
            _ => Err(PlaytestError::InvalidJson(format!(
                "{field} must be a finite number"
            ))),
        }
    }

    fn as_bool(&self, field: &str) -> Result<bool, PlaytestError> {
        match self {
            Self::Bool(b) => Ok(*b),
            _ => Err(PlaytestError::InvalidJson(format!(
                "{field} must be a bool"
            ))),
        }
    }

    fn as_arr(&self, field: &str) -> Result<&[Json], PlaytestError> {
        match self {
            Self::Arr(a) => Ok(a),
            _ => Err(PlaytestError::InvalidJson(format!(
                "{field} must be an array"
            ))),
        }
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn parse(input: &'a str) -> Result<Json, PlaytestError> {
        let mut p = Self {
            bytes: input.as_bytes(),
            pos: 0,
        };
        let val = p.value(0)?;
        p.skip_ws();
        if p.pos != p.bytes.len() {
            return Err(PlaytestError::InvalidJson(
                "trailing characters after JSON".into(),
            ));
        }
        Ok(val)
    }

    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn value(&mut self, depth: usize) -> Result<Json, PlaytestError> {
        if depth > MAX_JSON_DEPTH {
            return Err(PlaytestError::InvalidJson(format!(
                "JSON nesting exceeds MAX_JSON_DEPTH ({MAX_JSON_DEPTH})"
            )));
        }
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.object(depth + 1),
            Some(b'[') => self.array(depth + 1),
            Some(b'"') => self.string().map(Json::Str),
            Some(b't') => self.lit(b"true", Json::Bool(true)),
            Some(b'f') => self.lit(b"false", Json::Bool(false)),
            Some(b'n') => self.lit(b"null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(PlaytestError::InvalidJson(format!(
                "unexpected byte at offset {}",
                self.pos
            ))),
        }
    }

    fn lit(&mut self, want: &[u8], out: Json) -> Result<Json, PlaytestError> {
        if self.bytes[self.pos..].starts_with(want) {
            self.pos += want.len();
            Ok(out)
        } else {
            Err(PlaytestError::InvalidJson(format!(
                "invalid literal at offset {}",
                self.pos
            )))
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, PlaytestError> {
        self.pos += 1;
        let mut map = OrderedMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Obj(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(PlaytestError::InvalidJson(
                    "expected string object key".into(),
                ));
            }
            let k = self.string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(PlaytestError::InvalidJson("expected ':' after key".into()));
            }
            self.pos += 1;
            let v = self.value(depth)?;
            map.insert(k, v);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Json::Obj(map));
                }
                _ => return Err(PlaytestError::InvalidJson("expected ',' or '}'".into())),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Json, PlaytestError> {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            items.push(self.value(depth)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(PlaytestError::InvalidJson("expected ',' or ']'".into())),
            }
        }
    }

    fn string(&mut self) -> Result<String, PlaytestError> {
        self.pos += 1; // '"'
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b < 0x20 {
                return Err(PlaytestError::InvalidJson(
                    "unescaped control character".into(),
                ));
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self
                    .bytes
                    .get(self.pos)
                    .ok_or_else(|| PlaytestError::InvalidJson("unterminated escape".into()))?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let hi = self.hex4()?;
                        if (0xD800..=0xDBFF).contains(&hi) {
                            if !self.bytes[self.pos..].starts_with(b"\\u") {
                                return Err(PlaytestError::InvalidJson(
                                    "missing low surrogate".into(),
                                ));
                            }
                            self.pos += 2;
                            let lo = self.hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&lo) {
                                return Err(PlaytestError::InvalidJson(
                                    "invalid low surrogate".into(),
                                ));
                            }
                            let cp = 0x10000
                                + (((u32::from(hi) - 0xD800) << 10) | (u32::from(lo) - 0xDC00));
                            let ch = char::from_u32(cp).ok_or_else(|| {
                                PlaytestError::InvalidJson("invalid surrogate code point".into())
                            })?;
                            out.push(ch);
                        } else if (0xDC00..=0xDFFF).contains(&hi) {
                            return Err(PlaytestError::InvalidJson(
                                "unpaired low surrogate".into(),
                            ));
                        } else {
                            let ch = char::from_u32(u32::from(hi)).ok_or_else(|| {
                                PlaytestError::InvalidJson("invalid unicode escape".into())
                            })?;
                            out.push(ch);
                        }
                    }
                    _ => return Err(PlaytestError::InvalidJson("unknown escape sequence".into())),
                }
            } else {
                let rest = std::str::from_utf8(&self.bytes[self.pos..])
                    .map_err(|_| PlaytestError::InvalidJson("invalid UTF-8".into()))?;
                let ch = rest.chars().next().unwrap();
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err(PlaytestError::InvalidJson("unterminated string".into()))
    }

    fn hex4(&mut self) -> Result<u16, PlaytestError> {
        let slice = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| PlaytestError::InvalidJson("truncated \\u escape".into()))?;
        let s = std::str::from_utf8(slice)
            .map_err(|_| PlaytestError::InvalidJson("invalid \\u escape".into()))?;
        let val = u16::from_str_radix(s, 16)
            .map_err(|_| PlaytestError::InvalidJson("invalid hex in \\u escape".into()))?;
        self.pos += 4;
        Ok(val)
    }

    fn number(&mut self) -> Result<Json, PlaytestError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let mut is_float = false;
        while let Some(b'0'..=b'9') = self.peek() {
            self.pos += 1;
        }
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            while let Some(b'0'..=b'9') = self.peek() {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while let Some(b'0'..=b'9') = self.peek() {
                self.pos += 1;
            }
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| PlaytestError::InvalidJson("invalid number".into()))?;
        if is_float {
            let f: f64 = s
                .parse()
                .map_err(|_| PlaytestError::InvalidJson(format!("bad float '{s}'")))?;
            if !f.is_finite() {
                return Err(PlaytestError::InvalidJson("non-finite JSON number".into()));
            }
            Ok(Json::Float(f))
        } else {
            let n: i64 = s
                .parse()
                .map_err(|_| PlaytestError::InvalidJson(format!("bad integer '{s}'")))?;
            Ok(Json::Int(n))
        }
    }
}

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
                "{{\"save_b64\":{},\"bytes\":{}}}",
                quote(&crate::stdio::base64_encode(&bytes)),
                bytes.len()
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
            let report = session.replay_capsule_bytes(&bytes)?;
            let div = match report.first_divergence_tick {
                Some(t) => format!("\"{t}\""),
                None => "null".to_string(),
            };
            let detail = match &report.detail {
                Some(d) => quote(d),
                None => "null".to_string(),
            };
            Ok(format!(
                "{{\"matched\":{},\"end_tick\":\"{}\",\"final_hash\":\"{:#018x}\",\"first_divergence_tick\":{},\"detail\":{}}}",
                report.matched, report.end_tick, report.final_hash, div, detail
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

fn parse_point(v: &Json, name: &str) -> Result<[f32; 2], PlaytestError> {
    let arr = v.as_arr(name)?;
    if arr.len() != 2 {
        return Err(PlaytestError::InvalidJson(format!(
            "{name} must be a 2-element array [x, y]"
        )));
    }
    Ok([arr[0].as_f32(name)?, arr[1].as_f32(name)?])
}

fn parse_inline_observe_spec(
    obj: &OrderedMap<String, Json>,
) -> Result<Option<(ObserveMask, ViewId)>, PlaytestError> {
    let Some(mask_val) = obj.get(&"observe".to_string()) else {
        return Ok(None);
    };
    let mask = parse_mask(Some(mask_val))?;
    let view = ViewId(opt_u64(obj, "view", 0)? as u32);
    Ok(Some((mask, view)))
}

fn encode_advance_with_observe<G: Game, A: PlaytestAdapter<G>>(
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

fn parse_mask(v: Option<&Json>) -> Result<ObserveMask, PlaytestError> {
    let Some(v) = v else {
        return Ok(ObserveMask::STATE
            .union(ObserveMask::FACTS)
            .union(ObserveMask::EVENTS));
    };
    let arr = v.as_arr("mask")?;
    let mut mask = ObserveMask(0);
    for item in arr {
        match item.as_str("mask[]")? {
            "state" => mask = mask.union(ObserveMask::STATE),
            "facts" => mask = mask.union(ObserveMask::FACTS),
            "facts_delta" => mask = mask.union(ObserveMask::FACTS_DELTA),
            "events" => mask = mask.union(ObserveMask::EVENTS),
            "looks" => mask = mask.union(ObserveMask::LOOKS),
            "audio" => mask = mask.union(ObserveMask::AUDIO),
            "screenshot" => mask = mask.union(ObserveMask::SCREENSHOT),
            other => {
                return Err(PlaytestError::InvalidJson(format!(
                    "unknown observe mask '{other}'"
                )));
            }
        }
    }
    Ok(mask)
}

fn parse_filter(v: Option<&Json>) -> Result<LookFilter, PlaytestError> {
    let Some(v) = v else {
        return Ok(LookFilter::default());
    };
    let obj = v.as_obj()?;
    Ok(LookFilter {
        owner: obj
            .get(&"entity".to_string())
            .map(parse_owner)
            .transpose()?,
        overlay_only: obj
            .get(&"overlay_only".to_string())
            .map(|x| x.as_bool("overlay_only"))
            .transpose()?
            .unwrap_or(false),
        max_entries: obj
            .get(&"max_entries".to_string())
            .map(|x| x.as_u64("max_entries").map(|n| n as usize))
            .transpose()?,
    })
}

fn parse_owner(v: &Json) -> Result<Owner, PlaytestError> {
    let arr = v.as_arr("entity")?;
    if arr.len() != 2 {
        return Err(PlaytestError::InvalidJson(
            "entity must be [index, generation]".into(),
        ));
    }
    Ok(Owner::Entity(Entity {
        index: arr[0].as_u64("entity[0]")? as u32,
        generation: arr[1].as_u64("entity[1]")? as u32,
    }))
}

fn parse_phase(s: &str) -> Result<PointerPhase, PlaytestError> {
    match s {
        "down" => Ok(PointerPhase::Down),
        "move" => Ok(PointerPhase::Move),
        "up" => Ok(PointerPhase::Up),
        "cancel" => Ok(PointerPhase::Cancel),
        _ => Err(PlaytestError::InvalidJson(format!("unknown phase '{s}'"))),
    }
}

fn parse_stop(v: &Json) -> Result<StopOn, PlaytestError> {
    let obj = v.as_obj()?;
    if let Some(n) = obj.get(&"ticks".to_string()) {
        return Ok(StopOn::Ticks(n.as_u64("ticks")?));
    }
    if let Some(e) = obj.get(&"event".to_string()) {
        return Ok(StopOn::Event(e.as_str("event")?.to_string()));
    }
    if let Some(p) = obj.get(&"paused_is".to_string()) {
        return Ok(StopOn::PausedIs(p.as_bool("paused_is")?));
    }
    if let Some(k) = obj.get(&"fact_changed".to_string()) {
        return Ok(StopOn::FactChanged(k.as_str("fact_changed")?.to_string()));
    }
    if let Some(t) = obj.get(&"fact_threshold".to_string()) {
        let to = t.as_obj()?;
        let key = req(to, "key")?.as_str("key")?.to_string();
        let cmp = match req(to, "cmp")?.as_str("cmp")? {
            "lt" => Cmp::Lt,
            "le" => Cmp::Le,
            "eq" => Cmp::Eq,
            "ne" => Cmp::Ne,
            "ge" => Cmp::Ge,
            "gt" => Cmp::Gt,
            other => return Err(PlaytestError::InvalidJson(format!("unknown cmp '{other}'"))),
        };
        let value = if let Some(m) = to.get(&"milli".to_string()) {
            FactValue::Milli(m.as_i64("milli")?)
        } else {
            FactValue::Int(req(to, "int")?.as_i64("int")?)
        };
        return Ok(StopOn::FactThreshold { key, cmp, value });
    }
    if let Some(a) = obj.get(&"any".to_string()) {
        let arr = a.as_arr("any")?;
        let mut items = Vec::with_capacity(arr.len());
        for item in arr {
            items.push(parse_stop(item)?);
        }
        return Ok(StopOn::Any(items));
    }
    Err(PlaytestError::InvalidJson(
        "unrecognized stop predicate".into(),
    ))
}

fn req<'a>(obj: &'a OrderedMap<String, Json>, k: &str) -> Result<&'a Json, PlaytestError> {
    obj.get(&k.to_string())
        .ok_or_else(|| PlaytestError::InvalidJson(format!("missing '{k}'")))
}

fn opt_u64(obj: &OrderedMap<String, Json>, k: &str, default: u64) -> Result<u64, PlaytestError> {
    obj.get(&k.to_string())
        .map(|v| v.as_u64(k))
        .transpose()
        .map(|o| o.unwrap_or(default))
}

fn format_ok(id: Option<&str>, tick: u64, data: &str) -> String {
    let mut s = String::from("{\"ok\":true");
    if let Some(id) = id {
        let _ = write!(s, ",\"id\":{id}");
    }
    let _ = write!(s, ",\"tick\":\"{tick}\",\"data\":{data}}}");
    s
}

fn format_error(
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

fn encode_json_scalar(v: &Json) -> String {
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

fn encode_observation(obs: &Observation) -> String {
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

fn encode_owner(owner: &Owner) -> String {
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
fn quote(s: &str) -> String {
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

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn hex_decode(s: &str) -> Result<Vec<u8>, PlaytestError> {
    if !s.len().is_multiple_of(2) {
        return Err(PlaytestError::InvalidJson("odd hex payload length".into()));
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let b = s.as_bytes();
    for chunk in b.chunks_exact(2) {
        let pair = std::str::from_utf8(chunk)
            .map_err(|_| PlaytestError::InvalidJson("invalid hex UTF-8".into()))?;
        let val = u8::from_str_radix(pair, 16)
            .map_err(|_| PlaytestError::InvalidJson("invalid hex byte".into()))?;
        out.push(val);
    }
    Ok(out)
}
