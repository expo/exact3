use crate::types::{
    Cmp, FactValue, LookFilter, ObserveMask, PlaytestError, StopOn, MAX_JSON_DEPTH,
};
use exact_game_core::{Entity, Owner, PointerPhase, ViewId};
use exact_game_data::OrderedMap;

pub(super) enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(OrderedMap<String, Json>),
}

impl Json {
    pub(super) fn as_obj(&self) -> Result<&OrderedMap<String, Json>, PlaytestError> {
        match self {
            Self::Obj(m) => Ok(m),
            _ => Err(PlaytestError::InvalidJson("expected JSON object".into())),
        }
    }

    pub(super) fn as_str(&self, field: &str) -> Result<&str, PlaytestError> {
        match self {
            Self::Str(s) => Ok(s),
            _ => Err(PlaytestError::InvalidJson(format!(
                "{field} must be a string"
            ))),
        }
    }

    pub(super) fn as_u64(&self, field: &str) -> Result<u64, PlaytestError> {
        match self {
            Self::Int(n) if *n >= 0 => Ok(*n as u64),
            _ => Err(PlaytestError::InvalidJson(format!(
                "{field} must be a non-negative integer"
            ))),
        }
    }

    pub(super) fn as_i64(&self, field: &str) -> Result<i64, PlaytestError> {
        match self {
            Self::Int(n) => Ok(*n),
            _ => Err(PlaytestError::InvalidJson(format!(
                "{field} must be an integer"
            ))),
        }
    }

    pub(super) fn as_f32(&self, field: &str) -> Result<f32, PlaytestError> {
        match self {
            Self::Int(n) => Ok(*n as f32),
            Self::Float(f) if f.is_finite() => Ok(*f as f32),
            _ => Err(PlaytestError::InvalidJson(format!(
                "{field} must be a finite number"
            ))),
        }
    }

    pub(super) fn as_bool(&self, field: &str) -> Result<bool, PlaytestError> {
        match self {
            Self::Bool(b) => Ok(*b),
            _ => Err(PlaytestError::InvalidJson(format!(
                "{field} must be a bool"
            ))),
        }
    }

    pub(super) fn as_arr(&self, field: &str) -> Result<&[Json], PlaytestError> {
        match self {
            Self::Arr(a) => Ok(a),
            _ => Err(PlaytestError::InvalidJson(format!(
                "{field} must be an array"
            ))),
        }
    }
}

pub(super) struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    pub(super) fn parse(input: &'a str) -> Result<Json, PlaytestError> {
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

pub(super) fn parse_point(v: &Json, name: &str) -> Result<[f32; 2], PlaytestError> {
    let arr = v.as_arr(name)?;
    if arr.len() != 2 {
        return Err(PlaytestError::InvalidJson(format!(
            "{name} must be a 2-element array [x, y]"
        )));
    }
    Ok([arr[0].as_f32(name)?, arr[1].as_f32(name)?])
}

pub(super) fn parse_inline_observe_spec(
    obj: &OrderedMap<String, Json>,
) -> Result<Option<(ObserveMask, ViewId)>, PlaytestError> {
    let Some(mask_val) = obj.get(&"observe".to_string()) else {
        return Ok(None);
    };
    let mask = parse_mask(Some(mask_val))?;
    let view = ViewId(opt_u64(obj, "view", 0)? as u32);
    Ok(Some((mask, view)))
}

pub(super) fn parse_mask(v: Option<&Json>) -> Result<ObserveMask, PlaytestError> {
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

pub(super) fn parse_filter(v: Option<&Json>) -> Result<LookFilter, PlaytestError> {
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

pub(super) fn parse_owner(v: &Json) -> Result<Owner, PlaytestError> {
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

pub(super) fn parse_phase(s: &str) -> Result<PointerPhase, PlaytestError> {
    match s {
        "down" => Ok(PointerPhase::Down),
        "move" => Ok(PointerPhase::Move),
        "up" => Ok(PointerPhase::Up),
        "cancel" => Ok(PointerPhase::Cancel),
        _ => Err(PlaytestError::InvalidJson(format!("unknown phase '{s}'"))),
    }
}

pub(super) fn parse_stop(v: &Json) -> Result<StopOn, PlaytestError> {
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

pub(super) fn req<'a>(
    obj: &'a OrderedMap<String, Json>,
    k: &str,
) -> Result<&'a Json, PlaytestError> {
    obj.get(&k.to_string())
        .ok_or_else(|| PlaytestError::InvalidJson(format!("missing '{k}'")))
}

pub(super) fn opt_u64(
    obj: &OrderedMap<String, Json>,
    k: &str,
    default: u64,
) -> Result<u64, PlaytestError> {
    obj.get(&k.to_string())
        .map(|v| v.as_u64(k))
        .transpose()
        .map(|o| o.unwrap_or(default))
}

pub(super) fn hex_decode(s: &str) -> Result<Vec<u8>, PlaytestError> {
    let (pairs, tail) = s.as_bytes().as_chunks::<2>();
    if !tail.is_empty() {
        return Err(PlaytestError::InvalidJson("odd hex payload length".into()));
    }
    let mut out = Vec::with_capacity(pairs.len());
    for chunk in pairs {
        let pair = std::str::from_utf8(chunk)
            .map_err(|_| PlaytestError::InvalidJson("invalid hex UTF-8".into()))?;
        let val = u8::from_str_radix(pair, 16)
            .map_err(|_| PlaytestError::InvalidJson("invalid hex byte".into()))?;
        out.push(val);
    }
    Ok(out)
}
