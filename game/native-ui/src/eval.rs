//! Pure Contract HUD expression evaluator and CSS value parsers for `exact-game-ui`.
#![forbid(unsafe_code)]

use contract_syntax::{BinOp, Expr, ShapeDecl, TemplatePart, TypeExpr, UnOp};
use exact_layout::LengthValue;
use serde_json::{Map, Value as JsonValue};
use std::collections::BTreeMap;

pub(crate) fn default_for_type(
    ty: &TypeExpr,
    shapes: &BTreeMap<String, ShapeDecl>,
    depth: usize,
) -> JsonValue {
    if depth > 8 {
        return JsonValue::Null;
    }
    match ty {
        TypeExpr::Named(name, _) => match name.as_str() {
            "number" => JsonValue::from(0),
            "string" => JsonValue::String(String::new()),
            "bool" => JsonValue::Bool(false),
            other => {
                if let Some(shape) = shapes.get(other) {
                    let mut map = Map::new();
                    for f in &shape.fields {
                        map.insert(f.name.clone(), default_for_type(&f.ty, shapes, depth + 1));
                    }
                    JsonValue::Object(map)
                } else {
                    JsonValue::Null
                }
            }
        },
        TypeExpr::List(_, _) | TypeExpr::BoundedList(_, _, _) => JsonValue::Array(Vec::new()),
        TypeExpr::Option(_, _) => JsonValue::Null,
        TypeExpr::Enum(vals, _) => JsonValue::String(vals.first().cloned().unwrap_or_default()),
        TypeExpr::Id(_, _, _) => JsonValue::String(String::new()),
    }
}

pub(crate) fn parse_hex_color(s: &str) -> Option<[f32; 4]> {
    let trimmed = s.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        let bytes = hex.as_bytes();
        let hex_nibble = |b: u8| -> Option<u8> {
            match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                b'A'..=b'F' => Some(b - b'A' + 10),
                _ => None,
            }
        };
        let byte_at = |i: usize| -> Option<u8> {
            Some((hex_nibble(*bytes.get(i)?)? << 4) | hex_nibble(*bytes.get(i + 1)?)?)
        };
        return match bytes.len() {
            3 => {
                let r = hex_nibble(bytes[0])?;
                let g = hex_nibble(bytes[1])?;
                let b = hex_nibble(bytes[2])?;
                Some([
                    ((r << 4) | r) as f32 / 255.0,
                    ((g << 4) | g) as f32 / 255.0,
                    ((b << 4) | b) as f32 / 255.0,
                    1.0,
                ])
            }
            4 => {
                let r = hex_nibble(bytes[0])?;
                let g = hex_nibble(bytes[1])?;
                let b = hex_nibble(bytes[2])?;
                let a = hex_nibble(bytes[3])?;
                Some([
                    ((r << 4) | r) as f32 / 255.0,
                    ((g << 4) | g) as f32 / 255.0,
                    ((b << 4) | b) as f32 / 255.0,
                    ((a << 4) | a) as f32 / 255.0,
                ])
            }
            6 => Some([
                byte_at(0)? as f32 / 255.0,
                byte_at(2)? as f32 / 255.0,
                byte_at(4)? as f32 / 255.0,
                1.0,
            ]),
            8 => Some([
                byte_at(0)? as f32 / 255.0,
                byte_at(2)? as f32 / 255.0,
                byte_at(4)? as f32 / 255.0,
                byte_at(6)? as f32 / 255.0,
            ]),
            _ => None,
        };
    }
    if let Some(exact_color::Parsed::Legacy(rgba, _)) = exact_color::parse(trimmed) {
        return Some([
            f32::from(rgba.r) / 255.0,
            f32::from(rgba.g) / 255.0,
            f32::from(rgba.b) / 255.0,
            rgba.a as f32,
        ]);
    }
    None
}

pub(crate) fn parse_length(val: &JsonValue) -> Option<LengthValue> {
    match val {
        JsonValue::Number(n) => n.as_f64().map(|v| LengthValue::Px(v as f32)),
        JsonValue::String(s) => {
            let t = s.trim();
            if t == "auto" {
                return Some(LengthValue::Auto);
            }
            if let Some(pct) = t.strip_suffix('%') {
                return pct
                    .trim()
                    .parse::<f32>()
                    .ok()
                    .map(|p| LengthValue::Percent(p / 100.0));
            }
            let num = t.strip_suffix("px").unwrap_or(t).trim();
            num.parse::<f32>().ok().map(LengthValue::Px)
        }
        _ => None,
    }
}

pub(crate) fn parse_px(val: &JsonValue) -> Option<f32> {
    match val {
        JsonValue::Number(n) => n.as_f64().map(|v| v as f32),
        JsonValue::String(s) => {
            let t = s.trim();
            t.strip_suffix("px").unwrap_or(t).trim().parse::<f32>().ok()
        }
        _ => None,
    }
}

pub(crate) fn json_to_string(v: &JsonValue) -> String {
    match v {
        JsonValue::Null => String::new(),
        JsonValue::Bool(b) => b.to_string(),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else if let Some(f) = n.as_f64() {
                if f.fract() == 0.0 && f.abs() < 1e15 {
                    format!("{}", f as i64)
                } else {
                    format!("{f}")
                }
            } else {
                n.to_string()
            }
        }
        JsonValue::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub(crate) fn json_truthy(v: &JsonValue) -> bool {
    match v {
        JsonValue::Null => false,
        JsonValue::Bool(b) => *b,
        JsonValue::Number(n) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        JsonValue::String(s) => !s.is_empty(),
        JsonValue::Array(a) => !a.is_empty(),
        JsonValue::Object(m) => !m.is_empty(),
    }
}

pub(crate) fn json_number(v: &JsonValue) -> f64 {
    match v {
        JsonValue::Number(n) => n.as_f64().unwrap_or(0.0),
        JsonValue::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        JsonValue::String(s) => s.parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn json_eq(a: &JsonValue, b: &JsonValue) -> bool {
    match (a, b) {
        (JsonValue::Number(x), JsonValue::Number(y)) => {
            x.as_f64().zip(y.as_f64()).is_some_and(|(x, y)| x == y)
        }
        _ => a == b,
    }
}

pub(crate) fn num_json(v: f64) -> JsonValue {
    if v.is_finite() && v.fract() == 0.0 && v >= (i64::MIN as f64) && v <= (i64::MAX as f64) {
        JsonValue::from(v as i64)
    } else {
        serde_json::Number::from_f64(v)
            .map(JsonValue::Number)
            .unwrap_or(JsonValue::Null)
    }
}

pub(crate) struct EvalEnv<'a> {
    pub(crate) states: &'a BTreeMap<String, JsonValue>,
    pub(crate) resources: &'a BTreeMap<String, JsonValue>,
    pub(crate) locals: BTreeMap<String, JsonValue>,
}

impl<'a> EvalEnv<'a> {
    fn lookup(&self, name: &str) -> JsonValue {
        if let Some(v) = self.locals.get(name) {
            return v.clone();
        }
        if let Some(v) = self.states.get(name) {
            return v.clone();
        }
        if let Some(v) = self.resources.get(name) {
            return v.clone();
        }
        JsonValue::Null
    }

    pub(crate) fn eval(&self, expr: &Expr) -> JsonValue {
        match expr {
            Expr::Number(n, _) => num_json(*n),
            Expr::Str(s, _) => JsonValue::String(s.clone()),
            Expr::Bool(b, _) => JsonValue::Bool(*b),
            Expr::None(_) => JsonValue::Null,
            Expr::Some(inner, _) => self.eval(inner),
            Expr::List(items, _) => JsonValue::Array(items.iter().map(|e| self.eval(e)).collect()),
            Expr::Ident(name, _) => self.lookup(name),
            Expr::Template(parts, _) => {
                let mut out = String::new();
                for part in parts {
                    match part {
                        TemplatePart::Text(s) => out.push_str(s),
                        TemplatePart::Expr(e) => out.push_str(&json_to_string(&self.eval(e))),
                    }
                }
                JsonValue::String(out)
            }
            Expr::Member(obj, field, _) => {
                let base = self.eval(obj);
                match (&base, field.as_str()) {
                    (JsonValue::Object(map), _) => {
                        map.get(field).cloned().unwrap_or(JsonValue::Null)
                    }
                    (JsonValue::Array(arr), "length") => JsonValue::from(arr.len() as u64),
                    (JsonValue::String(s), "length") => JsonValue::from(s.chars().count() as u64),
                    _ => JsonValue::Null,
                }
            }
            Expr::Unary(op, inner, _) => {
                let v = self.eval(inner);
                match op {
                    UnOp::Neg => num_json(-json_number(&v)),
                    UnOp::Not => JsonValue::Bool(!json_truthy(&v)),
                }
            }
            Expr::Binary(op, lhs, rhs, _) => match op {
                BinOp::And => {
                    let a = self.eval(lhs);
                    if !json_truthy(&a) {
                        JsonValue::Bool(false)
                    } else {
                        JsonValue::Bool(json_truthy(&self.eval(rhs)))
                    }
                }
                BinOp::Or => {
                    let a = self.eval(lhs);
                    if json_truthy(&a) {
                        JsonValue::Bool(true)
                    } else {
                        JsonValue::Bool(json_truthy(&self.eval(rhs)))
                    }
                }
                _ => {
                    let a = self.eval(lhs);
                    let b = self.eval(rhs);
                    match op {
                        BinOp::Add => {
                            if a.is_string() || b.is_string() {
                                JsonValue::String(format!(
                                    "{}{}",
                                    json_to_string(&a),
                                    json_to_string(&b)
                                ))
                            } else {
                                num_json(json_number(&a) + json_number(&b))
                            }
                        }
                        BinOp::Sub => num_json(json_number(&a) - json_number(&b)),
                        BinOp::Mul => num_json(json_number(&a) * json_number(&b)),
                        BinOp::Div => {
                            let d = json_number(&b);
                            if d == 0.0 {
                                num_json(0.0)
                            } else {
                                num_json(json_number(&a) / d)
                            }
                        }
                        BinOp::Rem => {
                            let d = json_number(&b);
                            if d == 0.0 {
                                num_json(0.0)
                            } else {
                                num_json(json_number(&a) % d)
                            }
                        }
                        BinOp::Eq => JsonValue::Bool(json_eq(&a, &b)),
                        BinOp::Ne => JsonValue::Bool(!json_eq(&a, &b)),
                        BinOp::Lt => JsonValue::Bool(json_number(&a) < json_number(&b)),
                        BinOp::Le => JsonValue::Bool(json_number(&a) <= json_number(&b)),
                        BinOp::Gt => JsonValue::Bool(json_number(&a) > json_number(&b)),
                        BinOp::Ge => JsonValue::Bool(json_number(&a) >= json_number(&b)),
                        BinOp::And | BinOp::Or => unreachable!(),
                    }
                }
            },
            Expr::Ternary(cond, yes, no, _) => {
                if json_truthy(&self.eval(cond)) {
                    self.eval(yes)
                } else {
                    self.eval(no)
                }
            }
            Expr::Match {
                subject,
                var,
                some,
                none,
                ..
            } => {
                let subj = self.eval(subject);
                if subj.is_null() {
                    self.eval(none)
                } else {
                    let mut nested = EvalEnv {
                        states: self.states,
                        resources: self.resources,
                        locals: self.locals.clone(),
                    };
                    nested.locals.insert(var.clone(), subj);
                    nested.eval(some)
                }
            }
            Expr::Call(name, args, _) => self.eval_call(name, args),
            Expr::Let {
                name, value, body, ..
            } => {
                let val = self.eval(value);
                let mut nested = EvalEnv {
                    states: self.states,
                    resources: self.resources,
                    locals: self.locals.clone(),
                };
                nested.locals.insert(name.clone(), val);
                nested.eval(body)
            }
            _ => JsonValue::Null,
        }
    }

    fn eval_call(&self, name: &str, args: &[Expr]) -> JsonValue {
        let method = name.rsplit('.').next().unwrap_or(name);
        let vals: Vec<JsonValue> = args.iter().map(|a| self.eval(a)).collect();
        match method {
            "toLowerCase" | "lower" => {
                let s = vals.first().map(json_to_string).unwrap_or_default();
                JsonValue::String(s.to_lowercase())
            }
            "toUpperCase" | "upper" => {
                let s = vals.first().map(json_to_string).unwrap_or_default();
                JsonValue::String(s.to_uppercase())
            }
            "trim" => {
                let s = vals.first().map(json_to_string).unwrap_or_default();
                JsonValue::String(s.trim().to_string())
            }
            "includes" | "contains" => {
                let hay = vals.first().map(json_to_string).unwrap_or_default();
                let needle = vals.get(1).map(json_to_string).unwrap_or_default();
                JsonValue::Bool(hay.contains(&needle))
            }
            "startsWith" => {
                let hay = vals.first().map(json_to_string).unwrap_or_default();
                let needle = vals.get(1).map(json_to_string).unwrap_or_default();
                JsonValue::Bool(hay.starts_with(&needle))
            }
            "endsWith" => {
                let hay = vals.first().map(json_to_string).unwrap_or_default();
                let needle = vals.get(1).map(json_to_string).unwrap_or_default();
                JsonValue::Bool(hay.ends_with(&needle))
            }
            "len" | "length" => match vals.first() {
                Some(JsonValue::Array(a)) => JsonValue::from(a.len() as u64),
                Some(JsonValue::String(s)) => JsonValue::from(s.chars().count() as u64),
                _ => JsonValue::from(0),
            },
            "round" => num_json(vals.first().map(json_number).unwrap_or(0.0).round()),
            "floor" => num_json(vals.first().map(json_number).unwrap_or(0.0).floor()),
            "ceil" => num_json(vals.first().map(json_number).unwrap_or(0.0).ceil()),
            "abs" => num_json(vals.first().map(json_number).unwrap_or(0.0).abs()),
            "min" => {
                let a = vals.first().map(json_number).unwrap_or(0.0);
                let b = vals.get(1).map(json_number).unwrap_or(0.0);
                num_json(a.min(b))
            }
            "max" => {
                let a = vals.first().map(json_number).unwrap_or(0.0);
                let b = vals.get(1).map(json_number).unwrap_or(0.0);
                num_json(a.max(b))
            }
            _ => JsonValue::Null,
        }
    }
}
