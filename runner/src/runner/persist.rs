//! Persisted state (LLP 1116 D5): `state … persist` kept across launches.
//!
//! The value lives in the store (LLP 1018) under `exact.state.<name>`, a
//! runner-owned name beside the kept answers, as JSON text: a number as
//! JSON's (non-finite ones as `"NaN"`, `"Infinity"`, `"-Infinity"`), a
//! string, a bool, an option as `null` or its value, a list as an array.
//! At boot a stored value that decodes to the slot's type replaces the
//! initializer's; anything else keeps it and is journaled. After every
//! commit that stands — the boot's too — changed values within the limit
//! are kept. An oversized value leaves the store intact and is journaled
//! only when it changes.

use super::*;
use exact_plan::{TypeKind, TypesId};

/// The most a persisted value's text may hold.
pub const PERSIST_LIMIT: usize = 16 * 1024;

/// The store's name for persisted state `name`.
pub(crate) fn state_name(name: &str) -> String {
    let mut key = String::from(Store::STATE);
    key.push_str(name);
    key
}

/// The store's name for persisted slot `slot_idx`: uses `persist_keys` when declared
/// (`LLP 1229.005` D3.3), falling back to `exact.state.<name>` for legacy plans.
pub(crate) fn slot_state_name(plan: &Plan, slot_idx: usize) -> String {
    let key = plan
        .persist_key_for(exact_plan::SlotsId(slot_idx as u32))
        .unwrap_or_else(|| plan.str(plan.slots[slot_idx].name));
    state_name(key)
}

impl<D: DataSource> Runner<D> {
    /// Slot `i`'s boot value: the store's, when slot `i` is persisted and the
    /// stored text decodes to its type; else `v`, the initializer's.
    pub(super) fn restore_persisted(&mut self, i: usize, v: Value) -> Value {
        let row = &self.plan.slots[i];
        if !row.persist {
            return v;
        }
        let name = self.plan.str(row.name);
        let storage_key = slot_state_name(&self.plan, i);
        let Some(text) = self.store.kept(&storage_key) else {
            return v;
        };
        let stored = (text.len() <= PERSIST_LIMIT)
            .then(|| decode(&self.plan, row.ty, text))
            .flatten()
            .filter(|stored| stored.conforms(&self.plan, row.ty));
        match stored {
            Some(stored) => stored,
            None => {
                let line = format!(
                    "persisted state {name}: the stored value does not fit {}: the initial value stands",
                    type_name(&self.plan, row.ty)
                );
                self.log(line);
                v
            }
        }
    }

    /// After a commit stands, keep changed persisted values and report
    /// oversized ones once until they change.
    pub(super) fn persist_slots(&mut self) {
        for i in 0..self.plan.slots.len() {
            if !self.plan.slots[i].persist {
                continue;
            }
            let mut text = String::new();
            encode(&self.slots[i], &mut text);
            let name = self.plan.str(self.plan.slots[i].name);
            if text.len() > PERSIST_LIMIT {
                if self.persist_oversized.get(&i) == Some(&text) {
                    continue;
                }
                let line = format!(
                    "persisted state {name}: {} bytes is over the {PERSIST_LIMIT} a persisted \
                     value may hold: not kept (the store keeps its last value)",
                    text.len()
                );
                self.persist_oversized.insert(i, text);
                self.log(line);
                continue;
            }
            self.persist_oversized.remove(&i);
            let key = slot_state_name(&self.plan, i);
            if self.store.kept(&key) == Some(text.as_bytes()) {
                continue;
            }
            self.store.keep(&key, text.into_bytes());
        }
    }

    /// [`Runner::persist_slots`] at boot, journaled.
    pub(super) fn persist_boot(&mut self) {
        let since = self.store.writes().len();
        self.persist_slots();
        self.log_store_writes(since);
    }

    /// What the store keeps for persisted state `name`, decoded: `None` when
    /// `name` is not a persisted root slot, or nothing decodable is kept.
    pub fn persisted(&self, name: &str) -> Option<Value> {
        let (idx, row) = self
            .plan
            .slots
            .iter()
            .enumerate()
            .find(|(_, s)| s.persist && self.plan.str(s.name) == name)?;
        decode(
            &self.plan,
            row.ty,
            self.store.kept(&slot_state_name(&self.plan, idx))?,
        )
    }
}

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
        Value::Int(i) => {
            use std::fmt::Write;
            let _ = write!(out, "{i}");
        }
        Value::Float(n) if n.is_finite() => {
            let v = if *n == 0.0 { 0.0 } else { *n };
            exact_num::push_text!(out, "{}", exact_num::Shortest(v))
        }
        Value::Float(_) => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        v @ exact_plan::str_value!() => crate::agent::quote(v.text(), out),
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
pub(crate) fn decode_string(text: &[u8]) -> Option<String> {
    let mut r = persisted_reader!(text);
    let s = r.string()?;
    r.space();
    (r.at == r.b.len()).then_some(s)
}

/// A type as the journal names it.
fn type_name(plan: &Plan, ty: TypesId) -> String {
    let t = plan.type_(ty);
    let elem = || t.elem.map(|e| type_name(plan, e)).unwrap_or_default();
    match t.kind {
        TypeKind::Number => "number".into(),
        TypeKind::Int => "int".into(),
        TypeKind::Float => "float".into(),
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
    #[cfg(feature = "observe")]
    observed: Option<Observed<'a>>,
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
        if depth > persisted_depth!(self) {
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
            TypeKind::Int => {
                let n = self.number()?;
                if n.is_finite()
                    && n.fract() == 0.0
                    && n >= exact_plan::numeric::I53_MIN as f64
                    && n <= exact_plan::numeric::I53_MAX as f64
                {
                    Some(Value::Int(n as i64))
                } else {
                    None
                }
            }
            TypeKind::Float => {
                let n = self.number()?;
                n.is_finite()
                    .then_some(Value::Float(if n == 0.0 { 0.0 } else { n }))
            }
            #[cfg(feature = "observe")]
            TypeKind::String | TypeKind::Record if self.observes() => self.special(plan, ty, depth),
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
                #[cfg(feature = "observe")]
                if self.observes()
                    && plan
                        .list_maximum(ty)
                        .is_some_and(|n| items.len() > n.get() as usize)
                {
                    return None;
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
        #[cfg(not(feature = "observe"))]
        let rest = std::str::from_utf8(&self.b[self.at + 1..]).ok()?;
        #[cfg(feature = "observe")]
        let rest = self.tail()?;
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
#[cfg(feature = "state-schema")]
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

// Compile the persisted cursor with its original state and depth when observation is absent.
macro_rules! persisted_reader {
    ($text:expr) => {
        Reader {
            b: $text,
            at: 0,
            #[cfg(feature = "observe")]
            observed: None,
        }
    };
}
use persisted_reader;

macro_rules! persisted_depth {
    ($reader:ident) => {{
        #[cfg(feature = "observe")]
        {
            $reader.depth_limit()?
        }
        #[cfg(not(feature = "observe"))]
        {
            2
        }
    }};
}
use persisted_depth;

#[cfg(feature = "observe")]
struct Observed<'a> {
    text: &'a str,
    remaining: usize,
}

#[cfg(feature = "observe")]
impl<'a> Reader<'a> {
    fn depth_limit(&mut self) -> Option<usize> {
        let Some(observed) = &mut self.observed else {
            return Some(2);
        };
        observed.remaining = observed.remaining.checked_sub(1)?;
        Some(32)
    }

    fn observes(&self) -> bool {
        self.observed.is_some()
    }

    fn tail(&self) -> Option<&'a str> {
        match &self.observed {
            Some(observed) => observed.text.get(self.at + 1..),
            None => std::str::from_utf8(&self.b[self.at + 1..]).ok(),
        }
    }

    fn special(&mut self, plan: &Plan, ty: TypesId, depth: usize) -> Option<Value> {
        let shape = plan.type_(ty);
        if shape.kind == TypeKind::String {
            let value = Value::str(&self.string()?);
            return value.conforms(plan, ty).then_some(value);
        }
        if !self.eat("[") {
            return None;
        }
        let mut values = Vec::new();
        for field in shape.fields.iter() {
            if !values.is_empty() && !self.eat(",") {
                return None;
            }
            values.push(self.value(plan, plan.field(field).ty, depth + 1)?);
        }
        self.eat("]").then(|| Value::record(values))
    }
}

/// The observation reader accepts positional records up to 2 MiB, 65,536 values
/// and 32 levels. A value includes each scalar, option and collection.
#[cfg(feature = "observe")]
pub fn decode_observed(
    plan: &Plan,
    ty: TypesId,
    text: &str,
    examined: impl FnOnce(usize),
) -> Option<Value> {
    if text.len() > 2 * 1024 * 1024 {
        return None;
    }
    let mut reader = persisted_reader!(text.as_bytes());
    reader.observed = Some(Observed {
        text,
        remaining: 65_536,
    });
    let value = reader.value(plan, ty, 0)?;
    reader.space();
    examined(reader.at);
    (reader.at == reader.b.len()).then_some(value)
}
