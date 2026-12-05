//! Pure persisted state codecs and schema helpers (LLP 1070).
use super::json_fmt::quote;
use exact_plan::{Plan, TypeKind, TypesId, Value};

/// A persisted value as the store keeps it.
pub fn encode(v: &Value, out: &mut String) {
    match v {
        Value::Number(n) if n.is_nan() => out.push_str("\"NaN\""),
        Value::Number(n) if n.is_infinite() => out.push_str(if *n > 0.0 {
            "\"Infinity\""
        } else {
            "\"-Infinity\""
        }),
        Value::Number(n) => exact_num::push_text!(out, "{}", exact_num::Shortest(*n)),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        v @ exact_plan::str_value!() => super::json_fmt::quote(v.text(), out),
        Value::Option(None) | Value::Unit => out.push_str("null"),
        Value::Option(Some(v)) => encode(v, out),
        Value::List(items) | Value::Record(items) => {
            out.push('[');
            for (i, v) in items.iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                encode(v, out);
            }
            out.push(']');
        }
    }
}

/// `text` as a value of type `ty`: `None` when it is not one.
pub fn decode(plan: &Plan, ty: TypesId, text: &[u8]) -> Option<Value> {
    let mut r = persisted_reader!(text);
    let v = r.value(plan, ty, 0)?;
    r.space();
    (r.at == r.b.len()).then_some(v)
}

/// `text` as a JSON string, its escapes decoded: `None` when it is not one.
pub fn decode_string(text: &[u8]) -> Option<String> {
    let mut r = persisted_reader!(text);
    let s = r.string()?;
    r.space();
    (r.at == r.b.len()).then_some(s)
}

/// A type as the journal names it.
pub fn type_name(plan: &Plan, ty: TypesId) -> String {
    let t = plan.type_(ty);
    let elem = || t.elem.map(|e| type_name(plan, e)).unwrap_or_default();
    match t.kind {
        TypeKind::Number => "number".into(),
        TypeKind::String if t.fields.is_empty() => "string".into(),
        // An enum's members are its string type's fields.
        TypeKind::String => {
            let members: Vec<String> = (t.fields.iter())
                .map(|f| format!("{:?}", plan.str(plan.field(f).name)))
                .collect();
            format!("enum<{}>", members.join(", "))
        }
        TypeKind::Bool => "bool".into(),
        TypeKind::Option => format!("option<{}>", elem()),
        TypeKind::List => match plan.list_maximum(ty) {
            Some(maximum) => format!("{}[{maximum}]", elem()),
            None => format!("{}[]", elem()),
        },
        _ => "value of its type".into(),
    }
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}
impl Reader<'_> {
    fn space(&mut self) {
        while self.b.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
    }
    fn eat(&mut self, word: &str) -> bool {
        self.space();
        let hit = self.b[self.at..].starts_with(word.as_bytes());
        if hit {
            self.at += word.len();
        }
        hit
    }
    fn value(&mut self, plan: &Plan, ty: TypesId, depth: usize) -> Option<Value> {
        if depth > 2 {
            return None;
        }
        let t = plan.type_(ty);
        match t.kind {
            TypeKind::Number => match self.string() {
                Some(s) => match s.as_str() {
                    "NaN" => Some(Value::Number(f64::NAN)),
                    "Infinity" => Some(Value::Number(f64::INFINITY)),
                    "-Infinity" => Some(Value::Number(f64::NEG_INFINITY)),
                    _ => None,
                },
                None => self.number().map(Value::Number),
            },
            TypeKind::String => self.string().map(|s| Value::str(&s)),
            TypeKind::Bool if self.eat("true") => Some(Value::Bool(true)),
            TypeKind::Bool if self.eat("false") => Some(Value::Bool(false)),
            TypeKind::Option if self.eat("null") => Some(Value::Option(None)),
            TypeKind::Option => {
                let v = self.value(plan, t.elem?, depth + 1)?;
                Some(Value::Option(Some(std::rc::Rc::new(v))))
            }
            TypeKind::List => {
                let elem = t.elem?;
                if !self.eat("[") {
                    return None;
                }
                let mut items = Vec::new();
                if !self.eat("]") {
                    loop {
                        items.push(self.value(plan, elem, depth + 1)?);
                        if self.eat("]") {
                            break;
                        }
                        if !self.eat(",") {
                            return None;
                        }
                    }
                }
                Some(Value::list(items))
            }
            _ => None,
        }
    }
    fn number(&mut self) -> Option<f64> {
        self.space();
        let start = self.at;
        while self
            .b
            .get(self.at)
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E'))
        {
            self.at += 1;
        }
        let text = std::str::from_utf8(&self.b[start..self.at]).ok()?;
        let n = exact_num::parse_f64(text).ok()?;
        // JSON's numbers only: no `inf` or `nan` spellings, no bare `.5`.
        (n.is_finite()
            && text
                .trim_start_matches('-')
                .starts_with(|c: char| c.is_ascii_digit()))
        .then_some(n)
    }
    /// A JSON string, its escapes decoded; the cursor stays put when the
    /// next token is not one.
    fn string(&mut self) -> Option<String> {
        self.space();
        if self.b.get(self.at) != Some(&b'"') {
            return None;
        }
        let rest = std::str::from_utf8(&self.b[self.at + 1..]).ok()?;
        let mut out = String::new();
        let mut chars = rest.char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => {
                    self.at += 1 + i + 1;
                    return Some(out);
                }
                '\\' => match chars.next()?.1 {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    'u' => {
                        let mut unit = hex4(&mut chars)?;
                        if (0xD800..0xDC00).contains(&unit) {
                            if chars.next()?.1 != '\\' || chars.next()?.1 != 'u' {
                                return None;
                            }
                            let low = hex4(&mut chars)?;
                            if !(0xDC00..0xE000).contains(&low) {
                                return None;
                            }
                            unit = 0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
                        }
                        out.push(char::from_u32(unit)?);
                    }
                    c @ ('"' | '\\' | '/') => out.push(c),
                    _ => return None,
                },
                c if (c as u32) < 0x20 => return None,
                c => out.push(c),
            }
        }
        None
    }
}

/// Four hex digits of a `\u` escape.
fn hex4(chars: &mut std::str::CharIndices<'_>) -> Option<u32> {
    let h: String = chars.by_ref().take(4).map(|(_, c)| c).collect();
    (h.len() == 4).then(|| u32::from_str_radix(&h, 16).ok())?
}

/// Names and field order are significant. Plan-local identifiers are omitted.
pub fn state_schema(plan: &Plan) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;

    fn name(hash: &mut Sha256, text: &str) {
        hash.update((text.len() as u64).to_le_bytes());
        hash.update(text.as_bytes());
    }
    fn shape(
        plan: &Plan,
        ty: TypesId,
        depth: usize,
        seen: &mut BTreeMap<u32, [u8; 32]>,
    ) -> Result<[u8; 32], String> {
        if depth > 64 {
            return Err("state schema exceeds 64 levels; simplify the state type".into());
        }
        if let Some(digest) = seen.get(&ty.0) {
            return Ok(*digest);
        }
        let row = plan.type_(ty);
        let mut hash = Sha256::new();
        hash.update([row.kind as u8, u8::from(row.elem.is_some())]);
        name(&mut hash, plan.str(row.name));
        if let Some(elem) = row.elem {
            hash.update(shape(plan, elem, depth + 1, seen)?);
        }
        hash.update(row.fields.len.to_le_bytes());
        for id in row.fields.iter() {
            let field = plan.field(id);
            name(&mut hash, plan.str(field.name));
            hash.update(shape(plan, field.ty, depth + 1, seen)?);
        }
        let digest = hash.finalize().into();
        seen.insert(ty.0, digest);
        Ok(digest)
    }
    let mut seen = BTreeMap::new();
    let mut hash = Sha256::new();
    hash.update(b"exact3/state-schema/v1\0");
    for slot in plan.slots.iter().filter(|slot| slot.owner.is_none()) {
        name(&mut hash, plan.str(slot.name));
        hash.update(shape(plan, slot.ty, 0, &mut seen)?);
    }
    Ok(format!("{:x}", hash.finalize()))
}

macro_rules! persisted_reader {
    ($text:expr) => {
        Reader { b: $text, at: 0 }
    };
}
use persisted_reader;
