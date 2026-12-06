//! An expression as Contract source on one line, every composite in
//! parentheses, so that it can stand wherever a name stood. A method the
//! parser desugars (`xs.length`, `s.trim()`) is printed as the method.

use contract_syntax::{BinOp, Expr, TemplatePart, UnOp};

/// The expression's text.
pub fn expr(e: &Expr) -> String {
    match e {
        Expr::Number(n, _) if *n < 0.0 => format!("({})", number(*n)),
        Expr::Number(n, _) => number(*n),
        Expr::Str(s, _) => format!("\"{}\"", escape(s, '"')),
        Expr::Template(parts, _) => {
            let mut out = String::from("`");
            for p in parts {
                match p {
                    TemplatePart::Text(t) => out.push_str(&escape(t, '`')),
                    TemplatePart::Expr(x) => {
                        out.push_str("${");
                        out.push_str(&expr(x));
                        out.push('}');
                    }
                }
            }
            out.push('`');
            out
        }
        Expr::Bool(b, _) => b.to_string(),
        Expr::None(_) => "none".into(),
        Expr::List(items, _) => format!("[{}]", list(items)),
        Expr::Some(x, _) => format!("some({})", expr(x)),
        Expr::Ident(n, _) => n.clone(),
        Expr::Member(x, f, _) => format!("{}.{f}", atom(x)),
        Expr::Call(name, args, _) if name == "length" && args.len() == 1 => {
            format!("{}.length", atom(&args[0]))
        }
        Expr::Call(name, args, _)
            if contract_syntax::idioms::is_method(name) && !args.is_empty() =>
        {
            format!("{}.{name}({})", atom(&args[0]), list(&args[1..]))
        }
        Expr::Call(name, args, _) => format!("{name}({})", list(args)),
        Expr::NamedArg(name, x, _) => format!("{name}={}", expr(x)),
        Expr::Unary(UnOp::Neg, x, _) => format!("(-{})", atom(x)),
        Expr::Unary(UnOp::Not, x, _) => format!("(not {})", atom(x)),
        Expr::Binary(op, a, b, _) => format!("({} {} {})", expr(a), op_text(*op), expr(b)),
        Expr::Ternary(c, a, b, _) => format!("({} ? {} : {})", expr(c), expr(a), expr(b)),
        Expr::Match {
            subject,
            var,
            some,
            none,
            ..
        } => format!(
            "(match {} {{ case some({var}) => {}, case none => {} }})",
            expr(subject),
            expr(some),
            expr(none)
        ),
        Expr::ParseId {
            entity,
            carrier,
            expr: value,
            ..
        } => {
            format!("parseId<{entity}, {carrier}>({})", expr(value))
        }
        Expr::EnumVariant {
            enum_name,
            variant,
            args,
            ..
        } => {
            let payload = if args.is_empty() {
                String::new()
            } else {
                format!("({})", list(args))
            };
            format!("{enum_name}.{variant}{payload}")
        }
        Expr::EnumMatch { subject, arms, .. } => {
            let arms = arms
                .iter()
                .map(|arm| {
                    let qualifier = arm
                        .qualifier
                        .as_ref()
                        .map(|name| format!("{name}."))
                        .unwrap_or_default();
                    let payload = if arm.bindings.is_empty() {
                        String::new()
                    } else {
                        format!("({})", arm.bindings.join(", "))
                    };
                    format!(
                        "case {qualifier}{}{payload} => {}",
                        arm.variant,
                        expr(&arm.body)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("(match {} {{ {arms} }})", expr(subject))
        }
        Expr::Arrow { params, body, .. } => format!("({}) => {}", params.join(", "), expr(body)),
        // Compiler-only forms: no surface syntax spells them, and the
        // authored tree the rewrite reads never holds one.
        Expr::Let { .. } | Expr::Typed(..) => unreachable!("a compiler-only expression"),
    }
}

/// A receiver: a name, a field, a call or a literal stands as it is; any
/// other form is already parenthesized by [`expr`].
fn atom(e: &Expr) -> String {
    expr(e)
}

fn list(items: &[Expr]) -> String {
    items.iter().map(expr).collect::<Vec<_>>().join(", ")
}

fn number(n: f64) -> String {
    let s = format!("{}", n.abs());
    if n < 0.0 {
        format!("-{s}")
    } else {
        s
    }
}

fn escape(s: &str, quote: char) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '$' if quote == '`' => out.push_str("\\$"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn op_text(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Rem => "%",
        BinOp::Eq => "==",
        BinOp::Ne => "!=",
        BinOp::Lt => "<",
        BinOp::Le => "<=",
        BinOp::Gt => ">",
        BinOp::Ge => ">=",
        BinOp::And => "and",
        BinOp::Or => "or",
    }
}
