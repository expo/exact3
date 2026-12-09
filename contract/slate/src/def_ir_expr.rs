//! Expression type environment, match-pattern predicates, and `DefExpr` lowering
//! for `def_ir` (`LLP 1229.005` D1.3, D4.4).

use super::*;

#[derive(Clone)]
pub(super) struct ExprTypeEnv<'a> {
    pub(super) types: &'a BTreeMap<String, Ty>,
    pub(super) vars: BTreeMap<String, Ty>,
}

impl<'a> ExprTypeEnv<'a> {
    pub(super) fn new(types: &'a BTreeMap<String, Ty>) -> Self {
        Self {
            types,
            vars: BTreeMap::new(),
        }
    }

    pub(super) fn resolve(&self, ty: &Ty) -> Ty {
        let mut cur = ty.clone();
        for _ in 0..8 {
            if let Ty::Named(n) = &cur {
                if let Some(t) = self.types.get(n) {
                    if t != &cur {
                        cur = t.clone();
                        continue;
                    }
                }
            }
            break;
        }
        cur
    }

    pub(super) fn infer(&self, expr: &Expr) -> Ty {
        match expr {
            Expr::Int(_, _) => Ty::Int,
            Expr::Float(_, _) => Ty::Float,
            Expr::Bool(_, _) => Ty::Bool,
            Expr::Str(_, _)
            | Expr::Interpolated(_, _)
            | Expr::HexColor(_, _)
            | Expr::UnitLit(_, _)
            | Expr::Anchor(_, _) => Ty::Str,
            Expr::Null(_) => Ty::Null,
            Expr::Ident(n, _) => self.vars.get(n).cloned().unwrap_or(Ty::Unit),
            Expr::Unary { op, expr, .. } => match op {
                UnOp::Not => Ty::Bool,
                UnOp::Neg => {
                    if self.infer(expr) == Ty::Float {
                        Ty::Float
                    } else {
                        Ty::Int
                    }
                }
            },
            Expr::Binary {
                op, left, right, ..
            } => match op {
                BinOp::Eq
                | BinOp::Ne
                | BinOp::Lt
                | BinOp::Le
                | BinOp::Gt
                | BinOp::Ge
                | BinOp::And
                | BinOp::Or => Ty::Bool,
                BinOp::Add => {
                    let lt = self.infer(left);
                    let rt = self.infer(right);
                    if lt == Ty::Str || rt == Ty::Str {
                        Ty::Str
                    } else if lt == Ty::Float || rt == Ty::Float {
                        Ty::Float
                    } else {
                        Ty::Int
                    }
                }
                BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                    if self.infer(left) == Ty::Float || self.infer(right) == Ty::Float {
                        Ty::Float
                    } else {
                        Ty::Int
                    }
                }
            },
            Expr::Coalesce { left, right, .. } => match self.infer(left) {
                Ty::Option(inner) => *inner,
                Ty::Null => self.infer(right),
                other => other,
            },
            Expr::Ternary { yes, no, .. } => {
                let yt = self.infer(yes);
                if yt == Ty::Unit {
                    self.infer(no)
                } else {
                    yt
                }
            }
            Expr::Field { base, field, .. } => {
                let bt = self.resolve(&self.infer(base));
                match (&bt, field.as_str()) {
                    (Ty::Str, "scalars" | "utf16Length" | "utf8Bytes") => Ty::Int,
                    (Ty::List(_), "length") => Ty::Int,
                    (Ty::Record(fields), f) => fields
                        .iter()
                        .find(|(k, _)| k == f)
                        .map(|(_, t)| t.clone())
                        .unwrap_or(Ty::Unit),
                    _ => Ty::Unit,
                }
            }
            Expr::Call { callee, .. } => match callee.as_ref() {
                Expr::Ident(n, _) => match n.as_str() {
                    "IntToFloat" | "performanceNow" | "round" | "floor" | "ceil" => Ty::Float,
                    "truncToInt" | "roundToInt" | "floorToInt" | "indexOf" => Ty::Int,
                    "light-dark" | "Color" | "alpha" | "trim" | "toString" | "toFixed" => Ty::Str,
                    _ => Ty::Unit,
                },
                _ => Ty::Unit,
            },
            Expr::Record { fields, .. } => Ty::Record(
                fields
                    .iter()
                    .map(|(k, v)| (k.clone(), self.infer(v)))
                    .collect(),
            ),
            Expr::List { items, .. } => Ty::List(Box::new(
                items.first().map(|e| self.infer(e)).unwrap_or(Ty::Unit),
            )),
            Expr::NamedArg { value, .. } => self.infer(value),
            Expr::With { base, .. } => self.infer(base),
            Expr::Match { arms, .. } => {
                arms.first().map(|(_, e)| self.infer(e)).unwrap_or(Ty::Unit)
            }
            Expr::Index { base, .. } => match self.resolve(&self.infer(base)) {
                Ty::List(inner) => *inner,
                _ => Ty::Unit,
            },
            Expr::Lambda { body, .. } => self.infer(body),
            Expr::Hole(_) => Ty::Hole,
        }
    }

    pub(super) fn field_ordinal(&self, base: &Expr, field: &str) -> Option<u16> {
        let bt = self.resolve(&self.infer(base));
        if let Ty::Record(fields) = bt {
            fields
                .iter()
                .position(|(k, _)| k == field)
                .map(|p| p as u16)
        } else {
            None
        }
    }
}

pub(super) fn flatten_styles(
    styles: &BTreeMap<String, StyleDecl>,
    design: &DesignInput,
    env: &ExprTypeEnv<'_>,
    diags: &mut Vec<SlateDiag>,
) -> BTreeMap<String, FlattenedStyle> {
    let mut out = BTreeMap::new();
    for (name, decl) in styles {
        let mut flat = FlattenedStyle::default();
        let mut chain = Vec::new();
        let mut cur = Some(name.as_str());
        let mut seen = BTreeSet::new();
        while let Some(n) = cur {
            if !seen.insert(n) {
                diags.push(SlateDiag::new(
                    "D001",
                    format!("cyclic `style extends` chain at `{n}`"),
                    decl.span,
                ));
                break;
            }
            if let Some(d) = styles.get(n) {
                chain.push(d);
                cur = d.extends.as_deref();
            } else {
                break;
            }
        }
        // Oldest base first -> child last wins (`LLP 1225.000` D4).
        for d in chain.into_iter().rev() {
            if !d.when_blocks.is_empty() {
                diags.push(SlateDiag::new(
                    "E003",
                    format!(
                        "direct-PIC lowering does not support `when` blocks inside `style {}`",
                        d.name
                    ),
                    d.span,
                ));
            }
            for (k, v, _) in &d.props {
                let lowered = resolve_style_val(v, design, env, diags);
                flat.base.insert(k.clone(), lowered);
            }
            for (st_name, block) in &d.states {
                let code = match st_name.as_str() {
                    "hover" => 1u8,
                    "focus" => 2,
                    "pressed" => 3,
                    "disabled" => 4,
                    _ => continue,
                };
                let entry = flat.states.entry(code).or_default();
                for (k, v, _) in block {
                    entry.insert(k.clone(), resolve_style_val(v, design, env, diags));
                }
            }
        }
        out.insert(name.clone(), flat);
    }
    out
}

fn resolve_style_val(
    v: &Expr,
    design: &DesignInput,
    env: &ExprTypeEnv<'_>,
    diags: &mut Vec<SlateDiag>,
) -> DefExpr {
    if let Expr::Ident(name, _) = v {
        if let Some(tok) = design.tokens.get(name) {
            return DefExpr::Str(tok.clone());
        }
    }
    lower_expr(v, &BTreeMap::new(), env, diags)
}

pub(super) fn pattern_cond(scrut: &DefExpr, pat: &MatchPattern) -> Option<DefExpr> {
    match pat {
        MatchPattern::Wildcard(_) | MatchPattern::Ident(_, _) => None,
        MatchPattern::Int(n, _) => Some(DefExpr::Binary(
            BinOp::Eq,
            Box::new(scrut.clone()),
            Box::new(DefExpr::Int(*n)),
            BinOperandKind::Int,
        )),
        MatchPattern::Str(s, _) => Some(DefExpr::Binary(
            BinOp::Eq,
            Box::new(scrut.clone()),
            Box::new(DefExpr::Str(s.clone())),
            BinOperandKind::Str,
        )),
        MatchPattern::StrOr(ss, _) => {
            let mut iter = ss.iter().map(|s| {
                DefExpr::Binary(
                    BinOp::Eq,
                    Box::new(scrut.clone()),
                    Box::new(DefExpr::Str(s.clone())),
                    BinOperandKind::Str,
                )
            });
            let first = iter.next()?;
            Some(iter.fold(first, |acc, next| {
                DefExpr::Binary(
                    BinOp::Or,
                    Box::new(acc),
                    Box::new(next),
                    BinOperandKind::Other,
                )
            }))
        }
        MatchPattern::Bool(b, _) => Some(DefExpr::Binary(
            BinOp::Eq,
            Box::new(scrut.clone()),
            Box::new(DefExpr::Bool(*b)),
            BinOperandKind::Other,
        )),
        MatchPattern::Null(_) => Some(DefExpr::Binary(
            BinOp::Eq,
            Box::new(scrut.clone()),
            Box::new(DefExpr::Null),
            BinOperandKind::Other,
        )),
        MatchPattern::Variant { name, .. } => Some(DefExpr::Binary(
            BinOp::Eq,
            Box::new(scrut.clone()),
            Box::new(DefExpr::Str(name.clone())),
            BinOperandKind::Str,
        )),
        MatchPattern::Outcome { tag, .. } => Some(DefExpr::Binary(
            BinOp::Eq,
            Box::new(scrut.clone()),
            Box::new(DefExpr::Str(tag.clone())),
            BinOperandKind::Str,
        )),
    }
}

pub(super) fn lower_expr(
    expr: &Expr,
    subst: &BTreeMap<String, DefExpr>,
    env: &ExprTypeEnv<'_>,
    diags: &mut Vec<SlateDiag>,
) -> DefExpr {
    match expr {
        Expr::Int(n, _) => DefExpr::Int(*n),
        Expr::Float(f, _) => {
            let clean = if *f == 0.0 { 0.0 } else { *f };
            DefExpr::Float(clean)
        }
        Expr::Bool(b, _) => DefExpr::Bool(*b),
        Expr::Str(s, _) | Expr::HexColor(s, _) | Expr::UnitLit(s, _) | Expr::Anchor(s, _) => {
            DefExpr::Str(s.clone())
        }
        Expr::Interpolated(parts, _) => DefExpr::Interpolated(
            parts
                .iter()
                .map(|p| lower_expr(p, subst, env, diags))
                .collect(),
        ),
        Expr::Null(_) => DefExpr::Null,
        Expr::Ident(n, _) => subst
            .get(n)
            .cloned()
            .unwrap_or_else(|| DefExpr::Ident(n.clone())),
        Expr::Hole(span) => {
            diags.push(SlateDiag::new("H001", "hole reached DefIr lowering", *span));
            DefExpr::Null
        }
        Expr::Unary { op, expr, .. } => {
            let is_int = *op == UnOp::Neg && env.infer(expr) == Ty::Int;
            DefExpr::Unary(*op, Box::new(lower_expr(expr, subst, env, diags)), is_int)
        }
        Expr::Binary {
            op, left, right, ..
        } => {
            let lt = env.infer(left);
            let rt = env.infer(right);
            let kind = if lt == Ty::Str || rt == Ty::Str {
                BinOperandKind::Str
            } else if lt == Ty::Float || rt == Ty::Float {
                BinOperandKind::Float
            } else if lt == Ty::Int || rt == Ty::Int {
                BinOperandKind::Int
            } else {
                BinOperandKind::Other
            };
            DefExpr::Binary(
                *op,
                Box::new(lower_expr(left, subst, env, diags)),
                Box::new(lower_expr(right, subst, env, diags)),
                kind,
            )
        }
        Expr::Coalesce { left, right, .. } => {
            let l = lower_expr(left, subst, env, diags);
            let r = lower_expr(right, subst, env, diags);
            DefExpr::Ternary(
                Box::new(DefExpr::Binary(
                    BinOp::Ne,
                    Box::new(l.clone()),
                    Box::new(DefExpr::Null),
                    BinOperandKind::Other,
                )),
                Box::new(l),
                Box::new(r),
            )
        }
        Expr::Ternary { cond, yes, no, .. } => DefExpr::Ternary(
            Box::new(lower_expr(cond, subst, env, diags)),
            Box::new(lower_expr(yes, subst, env, diags)),
            Box::new(lower_expr(no, subst, env, diags)),
        ),
        Expr::Field { base, field, .. } => {
            let ord = env.field_ordinal(base, field);
            DefExpr::Field(
                Box::new(lower_expr(base, subst, env, diags)),
                field.clone(),
                ord,
            )
        }
        Expr::Call { callee, args, span } => match callee.as_ref() {
            Expr::Ident(n, _) if n == "light-dark" && args.len() == 2 => {
                let a = lower_expr(&args[0], subst, env, diags);
                let b = lower_expr(&args[1], subst, env, diags);
                match (&a, &b) {
                    (DefExpr::Str(sa), DefExpr::Str(sb)) => {
                        DefExpr::Str(format!("light-dark({sa}, {sb})"))
                    }
                    _ => DefExpr::Interpolated(vec![
                        DefExpr::Str("light-dark(".into()),
                        a,
                        DefExpr::Str(", ".into()),
                        b,
                        DefExpr::Str(")".into()),
                    ]),
                }
            }
            Expr::Ident(n, _) if n == "Color" && args.len() == 1 => {
                lower_expr(&args[0], subst, env, diags)
            }
            Expr::Ident(n, _) => DefExpr::Call(
                n.clone(),
                args.iter()
                    .map(|a| lower_expr(a, subst, env, diags))
                    .collect(),
            ),
            Expr::Field { base, field, .. } => {
                let mut all_args = Vec::with_capacity(args.len() + 1);
                all_args.push(lower_expr(base, subst, env, diags));
                for a in args {
                    all_args.push(lower_expr(a, subst, env, diags));
                }
                DefExpr::Call(field.clone(), all_args)
            }
            _ => {
                diags.push(SlateDiag::new(
                    "E003",
                    "direct-PIC lowering does not support dynamic call targets",
                    *span,
                ));
                DefExpr::Null
            }
        },
        Expr::Index { base, index, .. } => DefExpr::Call(
            "at".into(),
            vec![
                lower_expr(base, subst, env, diags),
                lower_expr(index, subst, env, diags),
            ],
        ),
        Expr::NamedArg { value, .. } => lower_expr(value, subst, env, diags),
        Expr::With { base, fields, .. } => {
            let mut out = vec![("__base".to_string(), lower_expr(base, subst, env, diags))];
            let mut ftys = Vec::new();
            for (k, v) in fields {
                ftys.push((k.clone(), env.infer(v)));
                out.push((k.clone(), lower_expr(v, subst, env, diags)));
            }
            DefExpr::Record(out, Ty::Record(ftys))
        }
        Expr::Match { subject, arms, .. } => {
            let scrut = lower_expr(subject, subst, env, diags);
            let mut acc = DefExpr::Null;
            for (pat, arm_expr) in arms.iter().rev() {
                let lowered_arm = lower_expr(arm_expr, subst, env, diags);
                acc = match pattern_cond(&scrut, pat) {
                    Some(cond) => {
                        DefExpr::Ternary(Box::new(cond), Box::new(lowered_arm), Box::new(acc))
                    }
                    None => lowered_arm,
                };
            }
            acc
        }
        Expr::Lambda { span, .. } => {
            diags.push(SlateDiag::new(
                "E003",
                "direct-PIC lowering does not support lambda expressions",
                *span,
            ));
            DefExpr::Null
        }
        Expr::Record { fields, .. } => {
            let ftys: Vec<(String, Ty)> = fields
                .iter()
                .map(|(k, v)| (k.clone(), env.infer(v)))
                .collect();
            DefExpr::Record(
                fields
                    .iter()
                    .map(|(k, v)| (k.clone(), lower_expr(v, subst, env, diags)))
                    .collect(),
                Ty::Record(ftys),
            )
        }
        Expr::List { items, .. } => DefExpr::List(
            items
                .iter()
                .map(|it| lower_expr(it, subst, env, diags))
                .collect(),
        ),
    }
}
