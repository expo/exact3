//! The session's evaluation of a state wait: the root state paths an expression reads, and
//! the expression over the values a host answers for them, in the existing VM. A host
//! carries no evaluator; this module is linked by the session alone.
use exact_engine_api::host_seams::format::formatting;
use exact_engine_api::host_seams::json_fmt::untyped_json;
use exact_engine_api::host_seams::router::RouterEval;
use exact_engine_api::host_seams::vm::{self, instructions, Env, Strings};
use exact_engine_api::host_seams::web_runtime::checked_router;
use exact_plan::{Opcode, Plan, TypeKind, TypesId, Value};
use std::collections::BTreeSet;

const MAX_OBSERVED_BYTES: usize = 2 * 1024 * 1024;
const MAX_OBSERVED_VALUES: usize = 65_535;
const MAX_OBSERVED_DEPTH: usize = 32;

/// Single-pass bounded JSON decoder for host state observations (records, enums, list caps).
pub fn decode_observed(
    plan: &Plan,
    ty: TypesId,
    text: &str,
    mut on_bytes: impl FnMut(usize),
) -> Option<Value> {
    if text.len() > MAX_OBSERVED_BYTES {
        return None;
    }
    on_bytes(text.len());
    let mut reader = ObservedReader {
        b: text.as_bytes(),
        at: 0,
        values: 0,
    };
    let value = reader.value(plan, ty, 0)?;
    reader.space();
    (reader.at == reader.b.len()).then_some(value)
}

struct ObservedReader<'a> {
    b: &'a [u8],
    at: usize,
    values: usize,
}

impl ObservedReader<'_> {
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
    fn tick(&mut self) -> Option<()> {
        self.values += 1;
        (self.values <= MAX_OBSERVED_VALUES).then_some(())
    }
    fn value(&mut self, plan: &Plan, ty: TypesId, depth: usize) -> Option<Value> {
        if depth > MAX_OBSERVED_DEPTH {
            return None;
        }
        let t = plan.type_(ty);
        match t.kind {
            TypeKind::Number => {
                self.tick()?;
                match self.string() {
                    Some(s) => match s.as_str() {
                        "NaN" => Some(Value::Number(f64::NAN)),
                        "Infinity" => Some(Value::Number(f64::INFINITY)),
                        "-Infinity" => Some(Value::Number(f64::NEG_INFINITY)),
                        _ => None,
                    },
                    None => self.number().map(Value::Number),
                }
            }
            TypeKind::String => {
                self.tick()?;
                let s = self.string()?;
                if !t.fields.is_empty()
                    && !t.fields.iter().any(|f| plan.str(plan.field(f).name) == s)
                {
                    return None;
                }
                Some(Value::str(&s))
            }
            TypeKind::Bool => {
                self.tick()?;
                if self.eat("true") {
                    Some(Value::Bool(true))
                } else if self.eat("false") {
                    Some(Value::Bool(false))
                } else {
                    None
                }
            }
            TypeKind::Option => {
                if self.eat("null") {
                    self.tick()?;
                    Some(Value::Option(None))
                } else {
                    let v = self.value(plan, t.elem?, depth + 1)?;
                    Some(Value::Option(Some(std::rc::Rc::new(v))))
                }
            }
            TypeKind::List => {
                let elem = t.elem?;
                let max = plan.list_maximum(ty).map(|m| m.get() as usize);
                if !self.eat("[") {
                    return None;
                }
                let mut items = Vec::new();
                if !self.eat("]") {
                    loop {
                        items.push(self.value(plan, elem, depth + 1)?);
                        if max.is_some_and(|m| items.len() > m) {
                            return None;
                        }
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
            TypeKind::Record => {
                if !self.eat("[") {
                    return None;
                }
                let mut fields = Vec::with_capacity(t.fields.len as usize);
                let mut iter = t.fields.iter().peekable();
                while let Some(fid) = iter.next() {
                    let f = plan.field(fid);
                    fields.push(self.value(plan, f.ty, depth + 1)?);
                    if iter.peek().is_some() && !self.eat(",") {
                        return None;
                    }
                }
                if !self.eat("]") {
                    return None;
                }
                Some(Value::record(fields))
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
        let n = text.parse::<f64>().ok()?;
        (n.is_finite()
            && text
                .trim_start_matches('-')
                .starts_with(|c: char| c.is_ascii_digit()))
        .then_some(n)
    }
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

fn hex4(chars: &mut std::str::CharIndices<'_>) -> Option<u32> {
    let h: String = chars.by_ref().take(4).map(|(_, c)| c).collect();
    (h.len() == 4).then(|| u32::from_str_radix(&h, 16).ok())?
}

/// The root state paths the compiled observations read, through the derives they read.
/// A resource or a mutation is not state a host answers, so it is refused by name.
pub fn paths(bytes: &[u8], names: &[String]) -> Result<Vec<String>, String> {
    let plan = Plan::decode(bytes).map_err(|e| e.to_string())?;
    let mut todo = names
        .iter()
        .map(|name| derive(&plan, name).map(|i| plan.derives[i].body))
        .collect::<Result<Vec<_>, _>>()?;
    let (mut out, mut seen) = (BTreeSet::new(), BTreeSet::new());
    while let Some(code) = todo.pop() {
        let code = instructions(plan.read_code(plan.code(code)).0)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("{e:?}"))?;
        for i in code {
            let at = i.args[0] as usize;
            let refused = match i.op {
                Opcode::LoadSlot => {
                    out.insert(plan.str(plan.slots[at].name).to_string());
                    None
                }
                Opcode::LoadDerive if seen.insert(at) => {
                    todo.push(plan.derives[at].body);
                    None
                }
                Opcode::LoadResource
                | Opcode::PendingResource
                | Opcode::FailedResource
                | Opcode::FailureResource
                | Opcode::CurrentResource => Some(("resource", plan.resources[at].name)),
                Opcode::PendingMutation | Opcode::FailedMutation | Opcode::FailureMutation => {
                    Some(("mutation", plan.mutations[at].name))
                }
                _ => None,
            };
            if let Some((kind, name)) = refused {
                return Err(format!(
                    "a state wait reads state and derives of state; `{}` is a {kind}: wait on the text it shows",
                    plan.str(name)
                ));
            }
        }
    }
    Ok(out.into_iter().collect())
}
/// The observations evaluated over a host's answer for `paths`, each printed as untyped JSON.
pub fn observed(
    bytes: &[u8],
    names: &[String],
    paths: &[String],
    values: &[String],
) -> Result<Vec<String>, String> {
    let mut plan = Plan::decode(bytes).map_err(|e| e.to_string())?;
    if values.len() != paths.len() {
        return Err(format!(
            "the host answered {} values for {} state paths",
            values.len(),
            paths.len()
        ));
    }
    // Every derive is read at evaluation, from the host's state, never from a cache.
    for row in plan.derives.iter_mut() {
        row.unsettled = true;
    }
    let slots = plan
        .slots
        .iter()
        .map(|s| match paths.iter().position(|p| p == plan.str(s.name)) {
            Some(i) if s.owner.is_none() => decode_observed(&plan, s.ty, &values[i], |_| {})
                .ok_or_else(|| format!("the host's value for `{}` does not decode", paths[i])),
            _ => Ok(Value::Unit),
        })
        .collect::<Result<Vec<_>, String>>()?;
    let derives = vec![None; plan.derives.len()];
    let strings = Strings::new(&plan);
    let router = checked_router(&plan).map_err(|e| format!("{e:?}"))?;
    let env = Env {
        demand: None,
        plan: &plan,
        strings: &strings,
        router: router.as_ref().map(|r| r as &dyn RouterEval),
        format: Some(formatting),
        geometry: None,
        slots: &slots,
        derives: &derives,
        resources: (&[]).into(),
        params: &[],
        frames: &[],
        now_ms: 0.0,
        pending_resources: (&[]).into(),
        current_resources: (&[]).into(),
        failed_resources: (&[]).into(),
        failed_why: (&[]).into(),
        pending_mutations: &[],
        failed_mutations: &[],
        store_dependent_derives: &[],
        store_dependent_resources: (&[]).into(),
    };
    let mut out = vec![];
    for name in names {
        let i = derive(&plan, name)?;
        let value = vm::eval(plan.code(plan.derives[i].body), &env, &[])
            .map_err(|e| format!("{e:?}"))?
            .value;
        if out.is_empty() && !matches!(value, Value::Bool(_)) {
            return Err(format!(
                "state expression must be boolean; has {:?}",
                plan.type_(plan.derives[i].ty).kind
            ));
        }
        let mut text = String::new();
        untyped_json(&value, &mut text);
        out.push(text);
    }
    Ok(out)
}

fn derive(plan: &Plan, name: &str) -> Result<usize, String> {
    plan.derives
        .iter()
        .position(|d| plan.str(d.name) == name)
        .ok_or_else(|| format!("missing compiled observation `{name}`"))
}

#[cfg(test)]
#[path = "observed_tests.rs"]
mod tests;
