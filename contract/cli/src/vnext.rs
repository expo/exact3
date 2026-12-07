//! Contract vNext driver passes (LLP 1218.000):
//! - Bounded compile-time evaluator for top-level `assert lhs === rhs` and `assert cond`
//!   (emits 0 bytes into the `Plan`).
//! - Structured `previews_json` export for source-resident `preview "..." (...)` blocks.
//! - Structured `why_json` provenance query tracing upstream dependencies and downstream
//!   readers of any declared state, derive/query, resource, prop, style, shape, or fn.

use crate::CompileError;
use contract_syntax::{BinOp, Expr, File, Node, Span, Stmt, TemplatePart, UnOp};
use std::collections::{BTreeMap, BTreeSet};

const MAX_EVAL_STEPS: usize = 4096;
const MAX_CALL_DEPTH: usize = 32;

/// Pure compile-time value used by `assert` evaluation.
#[derive(Debug, Clone, PartialEq)]
enum Val {
    Num(f64),
    Str(String),
    Bool(bool),
    Opt(Option<Box<Val>>),
    List(Vec<Val>),
    Record(String, BTreeMap<String, Val>),
    Enum(String, String, Vec<Val>),
}

impl std::fmt::Display for Val {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Val::Num(n) => {
                if n.fract() == 0.0 && n.abs() < 1e15 {
                    write!(f, "{}", *n as i64)
                } else {
                    write!(f, "{n}")
                }
            }
            Val::Str(s) => write!(f, "{s:?}"),
            Val::Bool(b) => write!(f, "{b}"),
            Val::Opt(None) => write!(f, "none"),
            Val::Opt(Some(v)) => write!(f, "some({v})"),
            Val::List(xs) => {
                write!(f, "[")?;
                for (i, x) in xs.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{x}")?;
                }
                write!(f, "]")
            }
            Val::Record(name, fields) => {
                write!(f, "{name}(")?;
                for (i, (k, v)) in fields.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{k}={v}")?;
                }
                write!(f, ")")
            }
            Val::Enum(en, var, args) => {
                write!(f, "{en}.{var}")?;
                if !args.is_empty() {
                    write!(f, "(")?;
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{a}")?;
                    }
                    write!(f, ")")?;
                }
                Ok(())
            }
        }
    }
}

struct Evaluator<'a> {
    file: &'a File,
    steps: usize,
    depth: usize,
}

impl<'a> Evaluator<'a> {
    fn new(file: &'a File) -> Self {
        Self {
            file,
            steps: 0,
            depth: 0,
        }
    }

    fn tick(&mut self, span: Span) -> Result<(), CompileError> {
        self.steps += 1;
        if self.steps > MAX_EVAL_STEPS {
            return Err(assert_err(
                "assert-budget",
                format!("compile-time `assert` exceeded {MAX_EVAL_STEPS} evaluation steps"),
                span,
            ));
        }
        Ok(())
    }

    fn eval(&mut self, expr: &Expr, env: &BTreeMap<String, Val>) -> Result<Val, CompileError> {
        self.tick(expr.span())?;
        match expr {
            Expr::Number(n, _) => Ok(Val::Num(*n)),
            Expr::Str(s, _) => Ok(Val::Str(s.clone())),
            Expr::Bool(b, _) => Ok(Val::Bool(*b)),
            Expr::None(_) => Ok(Val::Opt(None)),
            Expr::Some(inner, _) => Ok(Val::Opt(Some(Box::new(self.eval(inner, env)?)))),
            Expr::List(items, _) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(self.eval(item, env)?);
                }
                Ok(Val::List(out))
            }
            Expr::Template(parts, _) => {
                let mut out = String::new();
                for part in parts {
                    match part {
                        TemplatePart::Text(t) => out.push_str(t),
                        TemplatePart::Expr(e) => match self.eval(e, env)? {
                            Val::Str(s) => out.push_str(&s),
                            Val::Num(n) => {
                                if n.fract() == 0.0 && n.abs() < 1e15 {
                                    out.push_str(&format!("{}", n as i64));
                                } else {
                                    out.push_str(&n.to_string());
                                }
                            }
                            Val::Bool(b) => out.push_str(if b { "true" } else { "false" }),
                            other => out.push_str(&other.to_string()),
                        },
                    }
                }
                Ok(Val::Str(out))
            }
            Expr::Ident(name, span) => env.get(name).cloned().ok_or_else(|| {
                assert_err(
                    "assert-eval",
                    format!("unbound name `{name}` in `assert`"),
                    *span,
                )
            }),
            Expr::Member(obj, field, span) => match self.eval(obj, env)? {
                Val::Record(_, fields) => fields.get(field).cloned().ok_or_else(|| {
                    assert_err("assert-eval", format!("missing field `{field}`"), *span)
                }),
                other => Err(assert_err(
                    "assert-eval",
                    format!("cannot read `.{field}` on `{other}`"),
                    *span,
                )),
            },
            Expr::Unary(op, inner, span) => match (op, self.eval(inner, env)?) {
                (UnOp::Neg, Val::Num(n)) => Ok(Val::Num(-n)),
                (UnOp::Not, Val::Bool(b)) => Ok(Val::Bool(!b)),
                (_, other) => Err(assert_err(
                    "assert-eval",
                    format!("cannot apply `{op:?}` to `{other}`"),
                    *span,
                )),
            },
            Expr::Binary(op, a, b, span) => {
                match op {
                    BinOp::And => {
                        let Val::Bool(la) = self.eval(a, env)? else {
                            return Err(assert_err("assert-eval", "`&&` expects bool", *span));
                        };
                        return if !la {
                            Ok(Val::Bool(false))
                        } else {
                            self.eval(b, env)
                        };
                    }
                    BinOp::Or => {
                        let Val::Bool(la) = self.eval(a, env)? else {
                            return Err(assert_err("assert-eval", "`||` expects bool", *span));
                        };
                        return if la {
                            Ok(Val::Bool(true))
                        } else {
                            self.eval(b, env)
                        };
                    }
                    _ => {}
                }
                let va = self.eval(a, env)?;
                let vb = self.eval(b, env)?;
                match (op, va, vb) {
                    (BinOp::Add, Val::Num(x), Val::Num(y)) => Ok(Val::Num(x + y)),
                    (BinOp::Add, Val::Str(x), Val::Str(y)) => Ok(Val::Str(format!("{x}{y}"))),
                    (BinOp::Sub, Val::Num(x), Val::Num(y)) => Ok(Val::Num(x - y)),
                    (BinOp::Mul, Val::Num(x), Val::Num(y)) => Ok(Val::Num(x * y)),
                    (BinOp::Div, Val::Num(x), Val::Num(y)) => {
                        Ok(Val::Num(if y == 0.0 { 0.0 } else { x / y }))
                    }
                    (BinOp::Rem, Val::Num(x), Val::Num(y)) => {
                        Ok(Val::Num(if y == 0.0 { 0.0 } else { x % y }))
                    }
                    (BinOp::Eq, x, y) => Ok(Val::Bool(x == y)),
                    (BinOp::Ne, x, y) => Ok(Val::Bool(x != y)),
                    (BinOp::Lt, Val::Num(x), Val::Num(y)) => Ok(Val::Bool(x < y)),
                    (BinOp::Le, Val::Num(x), Val::Num(y)) => Ok(Val::Bool(x <= y)),
                    (BinOp::Gt, Val::Num(x), Val::Num(y)) => Ok(Val::Bool(x > y)),
                    (BinOp::Ge, Val::Num(x), Val::Num(y)) => Ok(Val::Bool(x >= y)),
                    (BinOp::Lt, Val::Str(x), Val::Str(y)) => Ok(Val::Bool(x < y)),
                    (BinOp::Le, Val::Str(x), Val::Str(y)) => Ok(Val::Bool(x <= y)),
                    (BinOp::Gt, Val::Str(x), Val::Str(y)) => Ok(Val::Bool(x > y)),
                    (BinOp::Ge, Val::Str(x), Val::Str(y)) => Ok(Val::Bool(x >= y)),
                    (_, x, y) => Err(assert_err(
                        "assert-eval",
                        format!("unsupported `{op:?}` on `{x}` and `{y}`"),
                        *span,
                    )),
                }
            }
            Expr::Ternary(cond, then, els, span) => match self.eval(cond, env)? {
                Val::Bool(true) => self.eval(then, env),
                Val::Bool(false) => self.eval(els, env),
                other => Err(assert_err(
                    "assert-eval",
                    format!("ternary condition must be bool, got `{other}`"),
                    *span,
                )),
            },
            Expr::Match {
                subject,
                var,
                some,
                none,
                span,
            } => match self.eval(subject, env)? {
                Val::Opt(Some(v)) => {
                    let mut inner = env.clone();
                    inner.insert(var.clone(), *v);
                    self.eval(some, &inner)
                }
                Val::Opt(None) => self.eval(none, env),
                other => Err(assert_err(
                    "assert-eval",
                    format!("`match` subject must be option, got `{other}`"),
                    *span,
                )),
            },
            Expr::Let {
                name, value, body, ..
            } => {
                let v = self.eval(value, env)?;
                let mut inner = env.clone();
                inner.insert(name.clone(), v);
                self.eval(body, &inner)
            }
            Expr::Typed(inner, _, _) => self.eval(inner, env),
            Expr::ParseId { expr, .. } => self.eval(expr, env),
            Expr::EnumVariant {
                enum_name,
                variant,
                args,
                ..
            } => {
                let mut vals = Vec::with_capacity(args.len());
                for a in args {
                    vals.push(self.eval(a, env)?);
                }
                Ok(Val::Enum(enum_name.clone(), variant.clone(), vals))
            }
            Expr::EnumMatch {
                subject,
                arms,
                span,
            } => {
                let Val::Enum(_, variant, payload) = self.eval(subject, env)? else {
                    return Err(assert_err(
                        "assert-eval",
                        "enum `match` expects enum value",
                        *span,
                    ));
                };
                let Some(arm) = arms.iter().find(|a| a.variant == variant) else {
                    return Err(assert_err(
                        "assert-eval",
                        format!("no arm for variant `{variant}`"),
                        *span,
                    ));
                };
                let mut inner = env.clone();
                for (b, v) in arm.bindings.iter().zip(payload) {
                    if b != "_" {
                        inner.insert(b.clone(), v);
                    }
                }
                self.eval(&arm.body, &inner)
            }
            Expr::Call(name, args, span) => self.eval_call(name, args, env, *span),
            Expr::NamedArg(_, v, _) => self.eval(v, env),
            Expr::Arrow { span, .. } => Err(assert_err(
                "assert-eval",
                "arrow function cannot be evaluated directly",
                *span,
            )),
        }
    }

    fn eval_call(
        &mut self,
        name: &str,
        args: &[Expr],
        env: &BTreeMap<String, Val>,
        span: Span,
    ) -> Result<Val, CompileError> {
        // 1. Shape record constructor.
        if let Some(shape) = self.file.shapes.iter().find(|s| s.name == name) {
            let mut fields = BTreeMap::new();
            for (i, a) in args.iter().enumerate() {
                match a {
                    Expr::NamedArg(k, v, _) => {
                        fields.insert(k.clone(), self.eval(v, env)?);
                    }
                    other => {
                        if let Some(f) = shape.fields.get(i) {
                            fields.insert(f.name.clone(), self.eval(other, env)?);
                        }
                    }
                }
            }
            return Ok(Val::Record(name.to_string(), fields));
        }

        // 2. Pure user `fn`.
        if let Some(func) = self.file.fns.iter().find(|f| f.name == name) {
            if self.depth >= MAX_CALL_DEPTH {
                return Err(assert_err(
                    "assert-budget",
                    format!("`assert` exceeded max call depth ({MAX_CALL_DEPTH})"),
                    span,
                ));
            }
            let mut fn_env = BTreeMap::new();
            for (p, a) in func.params.iter().zip(args) {
                fn_env.insert(p.name.clone(), self.eval(a, env)?);
            }
            self.depth += 1;
            let res = self.eval(&func.body, &fn_env);
            self.depth -= 1;
            return res;
        }

        // 3. Higher-order list stdlib (`map`, `filter`, `sortBy`).
        match name {
            "map" if args.len() == 2 => {
                let Val::List(xs) = self.eval(&args[0], env)? else {
                    return Err(assert_err("assert-eval", "`map` expects list", span));
                };
                let Expr::Arrow { params, body, .. } = &args[1] else {
                    return Err(assert_err("assert-eval", "`map` expects callback", span));
                };
                let mut out = Vec::with_capacity(xs.len());
                for (i, x) in xs.into_iter().enumerate() {
                    let mut inner = env.clone();
                    if let Some(p0) = params.first() {
                        inner.insert(p0.clone(), x);
                    }
                    if let Some(p1) = params.get(1) {
                        inner.insert(p1.clone(), Val::Num(i as f64));
                    }
                    out.push(self.eval(body, &inner)?);
                }
                return Ok(Val::List(out));
            }
            "filter" if args.len() == 2 => {
                let Val::List(xs) = self.eval(&args[0], env)? else {
                    return Err(assert_err("assert-eval", "`filter` expects list", span));
                };
                let Expr::Arrow { params, body, .. } = &args[1] else {
                    return Err(assert_err("assert-eval", "`filter` expects callback", span));
                };
                let mut out = Vec::new();
                for (i, x) in xs.into_iter().enumerate() {
                    let mut inner = env.clone();
                    if let Some(p0) = params.first() {
                        inner.insert(p0.clone(), x.clone());
                    }
                    if let Some(p1) = params.get(1) {
                        inner.insert(p1.clone(), Val::Num(i as f64));
                    }
                    if matches!(self.eval(body, &inner)?, Val::Bool(true)) {
                        out.push(x);
                    }
                }
                return Ok(Val::List(out));
            }
            "sortBy" if args.len() == 2 || args.len() == 3 => {
                let Val::List(xs) = self.eval(&args[0], env)? else {
                    return Err(assert_err("assert-eval", "`sortBy` expects list", span));
                };
                let Expr::Arrow { params, body, .. } = &args[1] else {
                    return Err(assert_err("assert-eval", "`sortBy` expects callback", span));
                };
                let desc = if let Some(dir) = args.get(2) {
                    matches!(self.eval(dir, env)?, Val::Str(ref s) if s == "desc")
                } else {
                    false
                };
                let mut keyed: Vec<(Val, Val)> = Vec::with_capacity(xs.len());
                for x in xs {
                    let mut inner = env.clone();
                    if let Some(p0) = params.first() {
                        inner.insert(p0.clone(), x.clone());
                    }
                    let k = self.eval(body, &inner)?;
                    keyed.push((k, x));
                }
                keyed.sort_by(|(ka, _), (kb, _)| {
                    let ord = match (ka, kb) {
                        (Val::Num(a), Val::Num(b)) => a.total_cmp(b),
                        (Val::Str(a), Val::Str(b)) => a.cmp(b),
                        _ => std::cmp::Ordering::Equal,
                    };
                    if desc {
                        ord.reverse()
                    } else {
                        ord
                    }
                });
                return Ok(Val::List(keyed.into_iter().map(|(_, x)| x).collect()));
            }
            _ => {}
        }

        // 4. First-order pure stdlib calls.
        let mut vals = Vec::with_capacity(args.len());
        for a in args {
            vals.push(self.eval(a, env)?);
        }
        eval_stdlib(name, &vals, span)
    }
}

fn eval_stdlib(name: &str, vals: &[Val], span: Span) -> Result<Val, CompileError> {
    match (name, vals) {
        ("length", [Val::List(xs)]) => Ok(Val::Num(xs.len() as f64)),
        ("length", [Val::Str(s)]) => Ok(Val::Num(s.chars().count() as f64)),
        ("isEmpty", [Val::List(xs)]) => Ok(Val::Bool(xs.is_empty())),
        ("isEmpty", [Val::Str(s)]) => Ok(Val::Bool(s.is_empty())),
        ("first", [Val::List(xs)]) => Ok(Val::Opt(xs.first().cloned().map(Box::new))),
        ("last", [Val::List(xs)]) => Ok(Val::Opt(xs.last().cloned().map(Box::new))),
        ("at", [Val::List(xs), Val::Num(idx)]) => {
            let len = xs.len() as isize;
            let mut i = *idx as isize;
            if i < 0 {
                i += len;
            }
            let item = if i >= 0 && i < len {
                Some(Box::new(xs[i as usize].clone()))
            } else {
                None
            };
            Ok(Val::Opt(item))
        }
        ("includes", [Val::List(xs), needle]) => Ok(Val::Bool(xs.iter().any(|x| x == needle))),
        ("includes", [Val::Str(s), Val::Str(sub)]) => Ok(Val::Bool(s.contains(sub.as_str()))),
        ("startsWith", [Val::Str(s), Val::Str(pre)]) => Ok(Val::Bool(s.starts_with(pre.as_str()))),
        ("endsWith", [Val::Str(s), Val::Str(suf)]) => Ok(Val::Bool(s.ends_with(suf.as_str()))),
        ("trim", [Val::Str(s)]) => Ok(Val::Str(s.trim().to_string())),
        ("toLowerCase", [Val::Str(s)]) => Ok(Val::Str(s.to_lowercase())),
        ("toUpperCase", [Val::Str(s)]) => Ok(Val::Str(s.to_uppercase())),
        ("concat", [Val::List(a), Val::List(b)]) => {
            let mut out = a.clone();
            out.extend(b.iter().cloned());
            Ok(Val::List(out))
        }
        ("concat", [Val::Str(a), Val::Str(b)]) => Ok(Val::Str(format!("{a}{b}"))),
        ("join", [Val::List(xs), Val::Str(sep)]) => {
            let parts: Vec<String> = xs
                .iter()
                .map(|v| match v {
                    Val::Str(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect();
            Ok(Val::Str(parts.join(sep)))
        }
        ("split", [Val::Str(s), Val::Str(sep)]) => Ok(Val::List(
            s.split(sep.as_str())
                .map(|p| Val::Str(p.to_string()))
                .collect(),
        )),
        ("replaceAll", [Val::Str(s), Val::Str(from), Val::Str(to)]) => {
            Ok(Val::Str(s.replace(from.as_str(), to.as_str())))
        }
        ("slice", [Val::List(xs), Val::Num(start)]) => {
            let s = (*start).max(0.0) as usize;
            Ok(Val::List(xs.get(s..).unwrap_or(&[]).to_vec()))
        }
        ("slice", [Val::List(xs), Val::Num(start), Val::Num(end)]) => {
            let s = (*start).max(0.0).min(xs.len() as f64) as usize;
            let e = (*end).max(s as f64).min(xs.len() as f64) as usize;
            Ok(Val::List(xs[s..e].to_vec()))
        }
        ("slice", [Val::Str(text), Val::Num(start)]) => {
            let chars: Vec<char> = text.chars().collect();
            let s = (*start).max(0.0).min(chars.len() as f64) as usize;
            Ok(Val::Str(chars[s..].iter().collect()))
        }
        ("slice", [Val::Str(text), Val::Num(start), Val::Num(end)]) => {
            let chars: Vec<char> = text.chars().collect();
            let s = (*start).max(0.0).min(chars.len() as f64) as usize;
            let e = (*end).max(s as f64).min(chars.len() as f64) as usize;
            Ok(Val::Str(chars[s..e].iter().collect()))
        }
        ("floor", [Val::Num(n)]) => Ok(Val::Num(n.floor())),
        ("ceil", [Val::Num(n)]) => Ok(Val::Num(n.ceil())),
        ("round", [Val::Num(n)]) => Ok(Val::Num(n.round())),
        ("abs", [Val::Num(n)]) => Ok(Val::Num(n.abs())),
        ("min", [Val::Num(a), Val::Num(b)]) => Ok(Val::Num(a.min(*b))),
        ("max", [Val::Num(a), Val::Num(b)]) => Ok(Val::Num(a.max(*b))),
        ("sum", [Val::List(xs)]) => {
            let total: f64 = xs
                .iter()
                .map(|v| match v {
                    Val::Num(n) => *n,
                    _ => 0.0,
                })
                .sum();
            Ok(Val::Num(total))
        }
        ("toFixed", [Val::Num(n), Val::Num(digits)]) => {
            let d = (*digits).clamp(0.0, 20.0) as usize;
            Ok(Val::Str(format!("{n:.d$}")))
        }
        ("toString", [Val::Str(s)]) => Ok(Val::Str(s.clone())),
        ("toString", [other]) => Ok(Val::Str(other.to_string())),
        ("formatId", [Val::Str(s)]) => Ok(Val::Str(s.clone())),
        ("formatId", [Val::Num(n)]) => Ok(Val::Str(Val::Num(*n).to_string())),
        ("parseNumber", [Val::Str(s)]) => Ok(Val::Opt(
            s.trim().parse::<f64>().ok().map(|n| Box::new(Val::Num(n))),
        )),
        _ => Err(assert_err(
            "assert-eval",
            format!("unsupported compile-time call `{name}` in `assert`"),
            span,
        )),
    }
}

fn assert_err(id: &str, message: impl Into<String>, span: Span) -> CompileError {
    CompileError {
        pass: "assert",
        id: id.into(),
        message: message.into(),
        span,
        file: None,
        related: Box::new([]),
    }
}

/// Evaluate all top-level `assert` declarations in `file` at compile time.
/// Emits 0 bytes into the `Plan`; fails loudly with `assert-failed` on mismatch.
pub(crate) fn eval_asserts(file: &File) -> Result<(), Vec<CompileError>> {
    let asserts = file.asserts();
    if asserts.is_empty() {
        return Ok(());
    }
    let env = BTreeMap::new();
    let mut errors = Vec::new();
    for a in asserts {
        let mut ev = Evaluator::new(file);
        match ev.eval(&a.lhs, &env) {
            Ok(lhs_val) => {
                if let Some(rhs) = &a.rhs {
                    match ev.eval(rhs, &env) {
                        Ok(rhs_val) => {
                            if lhs_val != rhs_val {
                                errors.push(assert_err(
                                    "assert-failed",
                                    format!(
                                        "compile-time assertion failed: expected `{rhs_val}`, got `{lhs_val}`"
                                    ),
                                    a.span,
                                ));
                            }
                        }
                        Err(e) => errors.push(e),
                    }
                } else if lhs_val != Val::Bool(true) {
                    errors.push(assert_err(
                        "assert-failed",
                        format!(
                            "compile-time assertion evaluated to `{lhs_val}` (expected `true`)"
                        ),
                        a.span,
                    ));
                }
            }
            Err(e) => errors.push(e),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Export all source-resident `preview "..." (...)` blocks in `file` as structured JSON.
pub fn previews_json(file: &File) -> serde_json::Value {
    let items: Vec<serde_json::Value> = file
        .previews()
        .iter()
        .map(|p| {
            let mut opts = serde_json::Map::new();
            for o in &p.options {
                let v = match &o.value {
                    Expr::Str(s, _) => serde_json::Value::String(s.clone()),
                    Expr::Number(n, _) => serde_json::json!(n),
                    Expr::Bool(b, _) => serde_json::Value::Bool(*b),
                    other => serde_json::Value::String(format!("{other:?}")),
                };
                opts.insert(o.name.clone(), v);
            }
            let components: Vec<String> = Node::walk(&p.body)
                .filter_map(|n| match n {
                    Node::Use { name, .. } => Some(name.clone()),
                    _ => None,
                })
                .collect();
            serde_json::json!({
                "name": p.name,
                "line": p.span.line,
                "options": opts,
                "components": components,
            })
        })
        .collect();
    serde_json::json!({ "previews": items })
}

/// Answer *"why does `<query>` have its value/type?"* with structured dependency provenance.
pub fn why_json(file: &File, query: &str) -> serde_json::Value {
    let mut matches = Vec::new();

    // Top-level `fn`.
    for f in &file.fns {
        if f.name == query {
            let reads = collect_ident_refs(&f.body);
            matches.push(serde_json::json!({
                "kind": "fn",
                "name": f.name,
                "line": f.span.line,
                "returnType": f.ret.to_string(),
                "reads": reads,
            }));
        }
    }

    // Top-level `shape`.
    for s in &file.shapes {
        if s.name == query {
            let fields: Vec<_> = s
                .fields
                .iter()
                .map(|f| serde_json::json!({ "name": f.name, "type": f.ty.to_string() }))
                .collect();
            matches.push(serde_json::json!({
                "kind": "shape",
                "name": s.name,
                "line": s.span.line,
                "fields": fields,
            }));
        }
    }

    // Component members (`prop`, `state`, `derive`/`query`, `resource`, `mutation`, `action`).
    for c in &file.components {
        for p in &c.props {
            if p.name == query || format!("{}.{}", c.name, p.name) == query {
                matches.push(serde_json::json!({
                    "kind": "prop",
                    "component": c.name,
                    "name": p.name,
                    "line": p.span.line,
                    "type": p.ty.as_ref().map(ToString::to_string),
                    "hasDefault": file.prop_default(&c.name, &p.name).is_some(),
                    "readBy": component_readers(c, &p.name),
                }));
            }
        }
        for st in &c.states {
            if st.name == query || format!("{}.{}", c.name, st.name) == query {
                let writers: Vec<String> = c
                    .actions
                    .iter()
                    .filter(|a| stmts_assign(&a.body, &st.name))
                    .map(|a| a.name.clone())
                    .collect();
                matches.push(serde_json::json!({
                    "kind": "state",
                    "component": c.name,
                    "name": st.name,
                    "line": st.span.line,
                    "reads": collect_ident_refs(&st.expr),
                    "writtenBy": writers,
                    "readBy": component_readers(c, &st.name),
                }));
            }
        }
        for d in &c.derives {
            if d.name == query || format!("{}.{}", c.name, d.name) == query {
                let reads = collect_ident_refs(&d.expr);
                matches.push(serde_json::json!({
                    "kind": "derive",
                    "component": c.name,
                    "name": d.name,
                    "line": d.span.line,
                    "reads": reads,
                    "readBy": component_readers(c, &d.name),
                }));
            }
        }
        for r in &c.resources {
            if r.name == query || format!("{}.{}", c.name, r.name) == query {
                let mut reads = BTreeSet::new();
                for a in &r.args {
                    reads.extend(collect_ident_refs(a));
                }
                if let Some(g) = &r.gate {
                    reads.extend(collect_ident_refs(g));
                }
                matches.push(serde_json::json!({
                    "kind": "resource",
                    "component": c.name,
                    "name": r.name,
                    "line": r.span.line,
                    "source": r.source,
                    "shape": r.shape.to_string(),
                    "reads": reads.into_iter().collect::<Vec<_>>(),
                    "readBy": component_readers(c, &r.name),
                }));
            }
        }
    }

    serde_json::json!({
        "query": query,
        "matches": matches,
    })
}

fn collect_ident_refs(expr: &Expr) -> Vec<String> {
    let mut names = BTreeSet::new();
    for sub in expr.walk() {
        match sub {
            Expr::Ident(n, _) => {
                names.insert(n.clone());
            }
            Expr::Call(n, _, _) => {
                names.insert(n.clone());
            }
            _ => {}
        }
    }
    names.into_iter().collect()
}

fn stmts_assign(stmts: &[Stmt], target: &str) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Assign { target: t, .. } => t == target,
        Stmt::If {
            then, otherwise, ..
        } => stmts_assign(then, target) || stmts_assign(otherwise, target),
        Stmt::Match { some, none, .. } => {
            stmts_assign(&some.1, target) || stmts_assign(none, target)
        }
        _ => false,
    })
}

fn component_readers(c: &contract_syntax::Component, target: &str) -> Vec<String> {
    let mut readers = Vec::new();
    for d in &c.derives {
        if collect_ident_refs(&d.expr).iter().any(|n| n == target) {
            readers.push(format!("derive:{}", d.name));
        }
    }
    for r in &c.resources {
        if r.args
            .iter()
            .chain(&r.gate)
            .any(|e| collect_ident_refs(e).iter().any(|n| n == target))
        {
            readers.push(format!("resource:{}", r.name));
        }
    }
    if Node::walk(&c.view).any(|n| match n {
        Node::Element {
            positional, attrs, ..
        } => positional
            .iter()
            .chain(attrs.iter().map(|a| &a.value))
            .any(|e| collect_ident_refs(e).iter().any(|id| id == target)),
        Node::Use { args, .. } => args
            .iter()
            .any(|a| collect_ident_refs(&a.value).iter().any(|id| id == target)),
        Node::When { cond, .. } => collect_ident_refs(cond).iter().any(|id| id == target),
        Node::Each { list, key, .. } => {
            collect_ident_refs(list).iter().any(|id| id == target)
                || collect_ident_refs(key).iter().any(|id| id == target)
        }
        Node::Match { subject, .. } => collect_ident_refs(subject).iter().any(|id| id == target),
        Node::Children { .. } => false,
    }) {
        readers.push("view".to_string());
    }
    readers
}
