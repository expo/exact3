//! Expression, field, call, and type-compatibility checking for Contract Slate HIR
//! (`LLP 1229.005` D1.2, D2.1, D4.4).

use super::*;

impl<'a> CheckCtx<'a> {
    pub(super) fn record_expr(&mut self, ty: Ty, res: Resolution) -> HirExprId {
        let id = HirExprId(self.expr_types.len() as u32);
        self.expr_types.push(ty);
        self.resolutions.push(res);
        id
    }

    pub(super) fn resolve_alias(&self, ty: &Ty) -> Ty {
        let mut cur = ty.clone();
        for _ in 0..8 {
            match &cur {
                Ty::Named(n) => {
                    if let Some(target) = self.types.get(n) {
                        if target != &cur {
                            cur = target.clone();
                            continue;
                        }
                    }
                    break;
                }
                _ => break,
            }
        }
        cur
    }

    pub(super) fn lookup(&self, name: &str) -> (Ty, Resolution) {
        for scope in self.locals.iter().rev() {
            if let Some((idx, ty)) = scope.get(name) {
                return (ty.clone(), Resolution::Local(*idx));
            }
        }
        if let Some((idx, ty)) = self.props.get(name) {
            return (ty.clone(), Resolution::Prop(*idx));
        }
        if let Some((idx, ty)) = self.states.get(name) {
            return (ty.clone(), Resolution::State(*idx));
        }
        if let Some((idx, ty)) = self.derives.get(name) {
            return (ty.clone(), Resolution::Derive(*idx));
        }
        if let Some(ty) = self.injects.get(name) {
            return (ty.clone(), Resolution::Builtin(name.to_string()));
        }
        if let Some(meta) = self.loads.get(name) {
            return (
                Ty::Load(Box::new(meta.ty.clone())),
                Resolution::Load(meta.idx),
            );
        }
        if let Some(meta) = self.sends.get(name) {
            return (
                Ty::Send(meta.params.clone(), Box::new(meta.reply.clone())),
                Resolution::Send(meta.idx),
            );
        }
        if let Some(ty) = self.collections.get(name) {
            return (ty.clone(), Resolution::Builtin(name.to_string()));
        }
        if let Some((idx, _)) = self.defs.get(name) {
            return (Ty::Unit, Resolution::Action(*idx));
        }
        if let Some((idx, args)) = self.events.get(name) {
            return (Ty::Event(args.clone()), Resolution::Event(*idx));
        }
        if let Some((_, ret)) = self.fns.get(name) {
            return (ret.clone(), Resolution::Builtin(name.to_string()));
        }
        if self.comp_styles.contains(name) || self.styles.contains_key(name) {
            return (Ty::Style, Resolution::Builtin(name.to_string()));
        }
        if let Some(ty) = self.module_decls.get(name) {
            return (ty.clone(), Resolution::Builtin(name.to_string()));
        }
        if let Some(ty) = self.types.get(name) {
            return (ty.clone(), Resolution::Builtin(name.to_string()));
        }
        if self.design.tokens.contains_key(name) {
            return (Ty::Color, Resolution::Builtin(name.to_string()));
        }
        if name.starts_with("parseId<")
            || exact_plan::Stdlib::from_name(name).is_some()
            || matches!(
                name,
                "env"
                    | "props"
                    | "nav"
                    | "route"
                    | "account"
                    | "Color"
                    | "light-dark"
                    | "IntToFloat"
                    | "truncToInt"
                    | "roundToInt"
                    | "floorToInt"
                    | "round"
                    | "floor"
                    | "ceil"
                    | "min"
                    | "max"
                    | "abs"
                    | "clamp"
                    | "sin"
                    | "cos"
                    | "trim"
                    | "t"
                    | "formatId"
                    | "parseId"
                    | "toString"
                    | "toLowerCase"
                    | "toUpperCase"
                    | "toFixed"
                    | "join"
                    | "slice"
                    | "includes"
                    | "startsWith"
                    | "endsWith"
                    | "indexOf"
                    | "lastIndexOf"
                    | "parseInt"
                    | "parseFloat"
                    | "parseNumber"
                    | "performanceNow"
                    | "exactTime"
                    | "exactAccount"
                    | "exactSignIn"
                    | "exactSignOut"
                    | "empty"
                    | "isEmpty"
                    | "alpha"
                    | "scalarOrder"
                    | "localeOrder"
                    | "some"
                    | "none"
                    | "ok"
                    | "err"
            )
        {
            return (Ty::Unit, Resolution::Builtin(name.to_string()));
        }
        (Ty::Unit, Resolution::Unresolved)
    }

    fn best_ident_suggestion(&self, needle: &str) -> Option<String> {
        let mut best_dist = 3usize;
        let mut best: Option<String> = None;
        let mut tied = false;
        let mut consider = |cand: &str| {
            let d = levenshtein(needle, cand);
            if d == 0 || d > 2 {
                return;
            }
            if d < best_dist {
                best_dist = d;
                best = Some(cand.to_string());
                tied = false;
            } else if d == best_dist && best.as_deref() != Some(cand) {
                tied = true;
            }
        };
        for scope in &self.locals {
            for k in scope.keys() {
                consider(k);
            }
        }
        for k in self.props.keys() {
            consider(k);
        }
        for k in self.states.keys() {
            consider(k);
        }
        for k in self.derives.keys() {
            consider(k);
        }
        for k in self.injects.keys() {
            consider(k);
        }
        for k in self.loads.keys() {
            consider(k);
        }
        for k in self.sends.keys() {
            consider(k);
        }
        for k in self.defs.keys() {
            consider(k);
        }
        for k in self.events.keys() {
            consider(k);
        }
        for k in self.fns.keys() {
            consider(k);
        }
        for k in self.collections.keys() {
            consider(k);
        }
        for k in self.styles.keys() {
            consider(k);
        }
        for k in &self.comp_styles {
            consider(k);
        }
        for k in self.module_decls.keys() {
            consider(k);
        }
        if tied {
            None
        } else {
            best
        }
    }

    pub(super) fn is_resolved_collection(&self, name: &str) -> bool {
        if !self.collections.contains_key(name) {
            return false;
        }
        for scope in self.locals.iter().rev() {
            if scope.contains_key(name) {
                return false;
            }
        }
        !self.props.contains_key(name)
            && !self.states.contains_key(name)
            && !self.derives.contains_key(name)
            && !self.injects.contains_key(name)
            && !self.loads.contains_key(name)
            && !self.sends.contains_key(name)
    }

    pub(super) fn check_id_compat(
        &mut self,
        expected: &Ty,
        actual: &Ty,
        span: Span,
        context: &str,
    ) {
        if let Ty::Id(exp_brand) = expected {
            match actual {
                Ty::Hole | Ty::Unit => {}
                Ty::Id(act_brand) if act_brand == exp_brand || act_brand.is_empty() => {}
                _ => {
                    self.diags.push(SlateDiag::new(
                        "H019",
                        format!(
                            "nominal ID mismatch in {context}: expected `Id<{exp_brand}>`, got `{actual:?}` (`LLP 1229.005` D1.2)"
                        ),
                        span,
                    ));
                }
            }
        } else if let Ty::Id(act_brand) = actual {
            if !matches!(expected, Ty::Hole | Ty::Unit | Ty::Option(_) | Ty::Null)
                && !act_brand.is_empty()
            {
                self.diags.push(SlateDiag::new(
                    "H019",
                    format!(
                        "nominal ID mismatch in {context}: expected `{expected:?}`, got `Id<{act_brand}>` (`LLP 1229.005` D1.2)"
                    ),
                    span,
                ));
            }
        }
    }

    pub(super) fn check_type_compat(
        &mut self,
        expected: &Ty,
        actual: &Ty,
        span: Span,
        context: &str,
    ) {
        let exp = self.resolve_alias(expected);
        let act = self.resolve_alias(actual);
        if matches!(exp, Ty::Hole | Ty::Unit) || matches!(act, Ty::Hole | Ty::Unit) {
            return;
        }
        if matches!(exp, Ty::Id(_)) || matches!(act, Ty::Id(_)) {
            if let Ty::Option(inner) = &exp {
                if act != Ty::Null {
                    self.check_type_compat(inner, &act, span, context);
                }
                return;
            }
            self.check_id_compat(&exp, &act, span, context);
            return;
        }
        match (&exp, &act) {
            (a, b) if a == b => {}
            (Ty::Option(_), Ty::Null) => {}
            (Ty::Option(inner), Ty::Option(a_inner)) => {
                self.check_type_compat(inner, a_inner, span, context);
            }
            (Ty::Option(inner), other) => {
                self.check_type_compat(inner, other, span, context);
            }
            (Ty::List(e_inner), Ty::List(a_inner)) => {
                if !matches!(a_inner.as_ref(), Ty::Unit | Ty::Hole) {
                    self.check_type_compat(e_inner, a_inner, span, context);
                }
            }
            (Ty::Int, Ty::Float) | (Ty::Float, Ty::Int) => {
                self.diags.push(
                    SlateDiag::new(
                        "H020",
                        format!(
                            "type mismatch in {context}: expected `{exp:?}`, got `{act:?}` (`int` and `float` never unify implicitly; `LLP 1229.005` D1.2)"
                        ),
                        span,
                    )
                    .with_fix("convert explicitly with `IntToFloat(...)`, `truncToInt(...)`, `roundToInt(...)`, or `floorToInt(...)`"),
                );
            }
            (
                Ty::Int | Ty::Float | Ty::Bool | Ty::Str | Ty::Color,
                Ty::Int | Ty::Float | Ty::Bool | Ty::Str | Ty::Color | Ty::List(_) | Ty::Record(_),
            ) => {
                self.diags.push(SlateDiag::new(
                    "H020",
                    format!("type mismatch in {context}: expected `{exp:?}`, got `{act:?}`"),
                    span,
                ));
            }
            _ => {}
        }
    }

    pub(super) fn unify_branch_types(&mut self, a: &Ty, b: &Ty, span: Span, context: &str) -> Ty {
        let ra = self.resolve_alias(a);
        let rb = self.resolve_alias(b);
        if ra == Ty::Hole || ra == Ty::Unit {
            return b.clone();
        }
        if rb == Ty::Hole || rb == Ty::Unit {
            return a.clone();
        }
        if ra == rb {
            return a.clone();
        }
        match (&ra, &rb) {
            (Ty::Null, Ty::Option(_)) => b.clone(),
            (Ty::Option(_), Ty::Null) => a.clone(),
            (Ty::Null, other) => Ty::Option(Box::new(other.clone())),
            (other, Ty::Null) => Ty::Option(Box::new(other.clone())),
            // Style-position color expressions like `sel ? light-dark(#..., #...) : "transparent"`.
            (Ty::Color, Ty::Str) | (Ty::Str, Ty::Color) => Ty::Color,
            (Ty::Style, Ty::Str) | (Ty::Str, Ty::Style) => Ty::Style,
            (Ty::Option(x), Ty::Option(y)) => {
                Ty::Option(Box::new(self.unify_branch_types(x, y, span, context)))
            }
            (Ty::List(x), Ty::List(y)) => {
                Ty::List(Box::new(self.unify_branch_types(x, y, span, context)))
            }
            (Ty::Id(_), _) | (_, Ty::Id(_)) => {
                self.check_id_compat(&ra, &rb, span, context);
                a.clone()
            }
            (Ty::Int, Ty::Float) | (Ty::Float, Ty::Int) => {
                self.diags.push(
                    SlateDiag::new(
                        "H020",
                        format!(
                            "incompatible branch types in {context}: `{ra:?}` vs `{rb:?}` (`LLP 1229.005` D1.2)"
                        ),
                        span,
                    )
                    .with_fix("convert explicitly with `IntToFloat(...)` or `*ToInt(...)`"),
                );
                Ty::Float
            }
            (
                Ty::Int | Ty::Float | Ty::Bool | Ty::Str | Ty::Color | Ty::List(_) | Ty::Record(_),
                Ty::Int | Ty::Float | Ty::Bool | Ty::Str | Ty::Color | Ty::List(_) | Ty::Record(_),
            ) => {
                self.diags.push(SlateDiag::new(
                    "H020",
                    format!("incompatible branch types in {context}: `{ra:?}` vs `{rb:?}`"),
                    span,
                ));
                a.clone()
            }
            _ => a.clone(),
        }
    }

    pub(super) fn infer_expr(&mut self, expr: &Expr, expected: Option<&Ty>) -> Ty {
        self.infer_expr_mode(expr, expected, false)
    }

    pub(super) fn infer_expr_mode(
        &mut self,
        expr: &Expr,
        expected: Option<&Ty>,
        allow_handle: bool,
    ) -> Ty {
        match expr {
            Expr::Int(_, _) => {
                self.record_expr(Ty::Int, Resolution::Unresolved);
                Ty::Int
            }
            Expr::Float(_, _) => {
                self.record_expr(Ty::Float, Resolution::Unresolved);
                Ty::Float
            }
            Expr::UnitLit(_, _) => {
                self.record_expr(Ty::Style, Resolution::Unresolved);
                Ty::Style
            }
            Expr::Bool(_, _) => {
                self.record_expr(Ty::Bool, Resolution::Unresolved);
                Ty::Bool
            }
            Expr::Str(_, _) | Expr::Anchor(_, _) => {
                self.record_expr(Ty::Str, Resolution::Unresolved);
                Ty::Str
            }
            Expr::HexColor(_, _) => {
                self.record_expr(Ty::Color, Resolution::Unresolved);
                Ty::Color
            }
            Expr::Null(_) => {
                self.record_expr(Ty::Null, Resolution::Unresolved);
                Ty::Null
            }
            Expr::Hole(span) => {
                let exp = expected.cloned().unwrap_or(Ty::Hole);
                self.holes.push(HirHole {
                    span: *span,
                    expected: exp,
                });
                self.record_expr(Ty::Hole, Resolution::Unresolved);
                Ty::Hole
            }
            Expr::Ident(name, span) => {
                if self.design.tokens.contains_key(name) {
                    self.design_outputs.used_tokens.insert(name.clone());
                }
                let (mut ty, res) = self.lookup(name);
                if matches!(res, Resolution::Unresolved) {
                    let mut diag = SlateDiag::new(
                        "H030",
                        format!("unbound identifier `{name}` (`LLP 1231.001` D1)"),
                        *span,
                    );
                    if let Some(suggestion) = self.best_ident_suggestion(name) {
                        diag = diag
                            .with_fix(format!("did you mean `{suggestion}`?"))
                            .with_possible_fix(
                                format!("Replace `{name}` with `{suggestion}`"),
                                span.start,
                                span.end,
                                suggestion,
                            );
                    }
                    self.diags.push(diag);
                }
                if !allow_handle {
                    if let Resolution::Load(_) = res {
                        if let Some(meta) = self.loads.get(name).cloned() {
                            if !meta.has_else {
                                self.diags.push(
                                    SlateDiag::new(
                                        "H028",
                                        format!(
                                            "bare load `{name}` has no `else` fallback; read `{name}.current ?? fallback` or `if let v = {name}.current:` (`LLP 1229.005` D2.1)"
                                        ),
                                        *span,
                                    )
                                    .with_fix(format!("replace `{name}` with `{name}.current`")),
                                );
                            }
                            ty = meta.ty;
                        }
                    }
                }
                if let Some(exp) = expected {
                    self.check_id_compat(exp, &ty, *span, &format!("identifier `{name}`"));
                }
                self.record_expr(ty.clone(), res);
                ty
            }
            Expr::Interpolated(parts, _) => {
                for p in parts {
                    self.infer_expr(p, None);
                }
                self.record_expr(Ty::Str, Resolution::Unresolved);
                Ty::Str
            }
            Expr::Unary { op, expr, .. } => {
                let inner = self.infer_expr(expr, None);
                let out = match op {
                    UnOp::Not => Ty::Bool,
                    UnOp::Neg => {
                        if inner == Ty::Float {
                            Ty::Float
                        } else {
                            Ty::Int
                        }
                    }
                };
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::Binary {
                op,
                left,
                right,
                span,
            } => {
                let lt = self.infer_expr(left, None);
                let rt = self.infer_expr(right, None);
                let out = if lt == Ty::Hole || rt == Ty::Hole {
                    Ty::Hole
                } else {
                    match op {
                        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                            if matches!(lt, Ty::Id(_)) || matches!(rt, Ty::Id(_)) {
                                if !matches!(lt, Ty::Null | Ty::Unit)
                                    && !matches!(rt, Ty::Null | Ty::Unit)
                                {
                                    self.check_id_compat(&lt, &rt, *span, "comparison");
                                }
                            } else if (lt == Ty::Int && rt == Ty::Float)
                                || (lt == Ty::Float && rt == Ty::Int)
                            {
                                let int_sp = if lt == Ty::Int {
                                    left.span()
                                } else {
                                    right.span()
                                };
                                let mut diag = SlateDiag::new(
                                    "H020",
                                    "cannot compare `int` and `float` implicitly; convert with `IntToFloat(...)` (`LLP 1229.005` D1.2)",
                                    *span,
                                )
                                .with_fix("wrap the `int` operand in `IntToFloat(...)`");
                                if int_sp.end > int_sp.start {
                                    diag = diag.with_possible_edits(
                                        "Wrap `int` operand in `IntToFloat(...)`",
                                        vec![
                                            crate::cst::ByteEdit {
                                                start: int_sp.start,
                                                end: int_sp.start,
                                                text: "IntToFloat(".into(),
                                            },
                                            crate::cst::ByteEdit {
                                                start: int_sp.end,
                                                end: int_sp.end,
                                                text: ")".into(),
                                            },
                                        ],
                                    );
                                }
                                self.diags.push(diag);
                            }
                            Ty::Bool
                        }
                        BinOp::And | BinOp::Or => Ty::Bool,
                        BinOp::Add if lt == Ty::Str || rt == Ty::Str => Ty::Str,
                        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                            if (lt == Ty::Int && rt == Ty::Float)
                                || (lt == Ty::Float && rt == Ty::Int)
                            {
                                let int_sp = if lt == Ty::Int {
                                    left.span()
                                } else {
                                    right.span()
                                };
                                let mut diag = SlateDiag::new(
                                    "H020",
                                    "cannot mix `int` and `float` implicitly; convert with `IntToFloat(...)` (`LLP 1229.001` D3.2)",
                                    *span,
                                )
                                .with_fix("wrap the `int` operand in `IntToFloat(...)`");
                                if int_sp.end > int_sp.start {
                                    diag = diag.with_possible_edits(
                                        "Wrap `int` operand in `IntToFloat(...)`",
                                        vec![
                                            crate::cst::ByteEdit {
                                                start: int_sp.start,
                                                end: int_sp.start,
                                                text: "IntToFloat(".into(),
                                            },
                                            crate::cst::ByteEdit {
                                                start: int_sp.end,
                                                end: int_sp.end,
                                                text: ")".into(),
                                            },
                                        ],
                                    );
                                }
                                self.diags.push(diag);
                                Ty::Float
                            } else if lt == Ty::Float || rt == Ty::Float {
                                Ty::Float
                            } else {
                                Ty::Int
                            }
                        }
                    }
                };
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::Coalesce {
                left, right, span, ..
            } => {
                let lt = self.infer_expr(left, None);
                let rt = self.infer_expr(right, expected);
                let out = match lt {
                    Ty::Option(inner) => self.unify_branch_types(&inner, &rt, *span, "`??`"),
                    Ty::Null => rt,
                    other => other,
                };
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::Ternary {
                cond,
                yes,
                no,
                span,
            } => {
                self.infer_expr(cond, Some(&Ty::Bool));
                let yt = self.infer_expr(yes, expected);
                let nt = self.infer_expr(no, expected);
                let out = self.unify_branch_types(&yt, &nt, *span, "ternary `? :`");
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::Field {
                base,
                field,
                optional,
                span,
            } => {
                // `props.foo` reads declared component prop `foo` directly (`LLP 1229.001` D5.1).
                if let Expr::Ident(bname, _) = base.as_ref() {
                    if bname == "props" {
                        if let Some((idx, ty)) = self.props.get(field) {
                            let ty = ty.clone();
                            self.record_expr(ty.clone(), Resolution::Prop(*idx));
                            return ty;
                        }
                    }
                }
                let bt = self.infer_expr_mode(base, None, true);
                let out = self.infer_field_access(base, &bt, field, *optional, *span);
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::Index { base, index, span } => {
                let bt = self.infer_expr(base, None);
                let _ = self.infer_expr(index, Some(&Ty::Int));
                let resolved = self.resolve_alias(&bt);
                let out = match resolved {
                    Ty::List(inner) => *inner,
                    Ty::Hole | Ty::Unit => Ty::Unit,
                    other => {
                        self.diags.push(SlateDiag::new(
                            "H025",
                            format!("cannot index non-list type `{other:?}` (`LLP 1229.005` D1.2)"),
                            *span,
                        ));
                        Ty::Unit
                    }
                };
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::Call { callee, args, span } => {
                let out = self.infer_call_expr(callee, args, *span);
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::NamedArg { value, .. } => self.infer_expr(value, expected),
            Expr::With { base, fields, .. } => {
                let bt = self.infer_expr(base, expected);
                for (_, v) in fields {
                    self.infer_expr(v, None);
                }
                self.record_expr(bt.clone(), Resolution::Unresolved);
                bt
            }
            Expr::Match {
                subject,
                arms,
                span: _,
            } => {
                let st = self.infer_expr_mode(subject, None, true);
                let pats: Vec<&MatchPattern> = arms.iter().map(|(p, _)| p).collect();
                check_match_patterns(&st, &pats, self.sums, self.diags);
                let mut out = Ty::Hole;
                for (pat, body) in arms {
                    let mut scope = BTreeMap::new();
                    bind_pattern_vars(pat, &st, self.sums, self.types, &mut scope);
                    self.locals.push(scope);
                    let bt = self.infer_expr(body, expected);
                    self.locals.pop();
                    if bt != Ty::Hole {
                        out = if out == Ty::Hole {
                            bt
                        } else {
                            self.unify_branch_types(&out, &bt, body.span(), "match arm")
                        };
                    }
                }
                if out == Ty::Hole {
                    out = Ty::Unit;
                }
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::Lambda { params, body, .. } => {
                let mut scope = BTreeMap::new();
                for (i, p) in params.iter().enumerate() {
                    scope.insert(p.clone(), (i as u32, Ty::Unit));
                }
                self.locals.push(scope);
                let bt = self.infer_expr(body, None);
                self.locals.pop();
                self.record_expr(bt.clone(), Resolution::Unresolved);
                bt
            }
            Expr::Record { fields, .. } => {
                let ftys: Vec<(String, Ty)> = fields
                    .iter()
                    .map(|(k, v)| (k.clone(), self.infer_expr(v, None)))
                    .collect();
                let ty = Ty::Record(ftys);
                self.record_expr(ty.clone(), Resolution::Unresolved);
                ty
            }
            Expr::List { items, .. } => {
                let mut elem = Ty::Unit;
                for it in items {
                    let t = self.infer_expr(it, None);
                    if elem == Ty::Unit && t != Ty::Hole {
                        elem = t;
                    }
                }
                let ty = Ty::List(Box::new(elem));
                self.record_expr(ty.clone(), Resolution::Unresolved);
                ty
            }
        }
    }

    fn infer_field_access(
        &mut self,
        base: &Expr,
        bt: &Ty,
        field: &str,
        optional: bool,
        span: Span,
    ) -> Ty {
        if *bt == Ty::Str && field == "length" {
            let mut diag = SlateDiag::new(
                "H018",
                "bare `string.length` is removed in Slate v1; use `.scalars` (Unicode scalars), `.utf16Length`, or `.utf8Bytes` (`LLP 1229.001` D3.1)",
                span,
            )
            .with_fix("replace `.length` with `.scalars` (or `.utf16Length` at host/IME seams)");
            let field_len = "length".len() as u32;
            if span.end >= span.start + field_len {
                diag = diag.with_machine_fix(
                    "Replace `.length` with `.scalars`",
                    span.end - field_len,
                    span.end,
                    "scalars",
                );
            }
            self.diags.push(diag);
            return Ty::Int;
        }
        if let Ty::Load(inner) = bt {
            let meta = match base {
                Expr::Ident(lname, _) => self.loads.get(lname).cloned(),
                _ => None,
            };
            let lname = match base {
                Expr::Ident(n, _) => n.as_str(),
                _ => "load",
            };
            match field {
                "idle" => {
                    if meta.as_ref().is_some_and(|m| !m.gated) {
                        self.diags.push(SlateDiag::new(
                            "H028",
                            format!(
                                "`.idle` is invalid on ungated load `{lname}` (`LLP 1229.005` D2.1)"
                            ),
                            span,
                        ));
                    }
                    return Ty::Bool;
                }
                "pending" | "refreshing" | "fresh" | "failed" | "stale" | "loading" | "faulted" => {
                    return Ty::Bool;
                }
                "current" => return Ty::Option(inner.clone()),
                "err" => return Ty::Option(Box::new(Ty::Named("Failure".into()))),
                "ok" => {
                    self.diags.push(
                        SlateDiag::new(
                            "H028",
                            format!(
                                "`{lname}.ok` is retired on `load`; use `{lname}.fresh` (or `{lname}.current != null`) (`LLP 1229.005` D2.1)"
                            ),
                            span,
                        )
                        .with_fix(format!("replace `{lname}.ok` with `{lname}.fresh`")),
                    );
                    return Ty::Bool;
                }
                "busy" => {
                    self.diags.push(
                        SlateDiag::new(
                            "H028",
                            format!(
                                "`{lname}.busy` is retired on `load`; use `{lname}.loading` (`LLP 1229.005` D2.1)"
                            ),
                            span,
                        )
                        .with_fix(format!("replace `{lname}.busy` with `{lname}.loading`")),
                    );
                    return Ty::Bool;
                }
                "value" => {
                    let has_else = meta.as_ref().is_some_and(|m| m.has_else);
                    let fix = if has_else {
                        format!("replace `{lname}.value` with `{lname}`")
                    } else {
                        format!("replace `{lname}.value` with `{lname}.current`")
                    };
                    self.diags.push(
                        SlateDiag::new(
                            "H028",
                            format!(
                                "`{lname}.value` is retired on `load`; use `{lname}.current` (or bare `{lname}` when `else` is declared) (`LLP 1229.005` D2.1)"
                            ),
                            span,
                        )
                        .with_fix(fix),
                    );
                    return if has_else {
                        (**inner).clone()
                    } else {
                        Ty::Option(inner.clone())
                    };
                }
                _ => {
                    if meta.as_ref().is_some_and(|m| m.has_else) {
                        return self.infer_field_access(base, inner, field, optional, span);
                    }
                    self.diags.push(SlateDiag::new(
                        "H025",
                        format!(
                            "unknown field `{field}` on `load` handle `{lname}` (declare `else` or read `{lname}.current`) (`LLP 1229.005` D2.1)"
                        ),
                        span,
                    ));
                    return Ty::Unit;
                }
            }
        }
        if let Ty::Send(_, reply) = bt {
            let sname = match base {
                Expr::Ident(n, _) => n.as_str(),
                _ => "send",
            };
            return match field {
                "idle" | "pending" | "ok" | "failed" | "faulted" | "at_capacity" => Ty::Bool,
                "current" => Ty::Option(reply.clone()),
                "err" => Ty::Option(Box::new(Ty::Named("Failure".into()))),
                "atCapacity" => {
                    self.diags.push(
                        SlateDiag::new(
                            "H028",
                            format!(
                                "`{sname}.atCapacity` is renamed to snake_case `{sname}.at_capacity` (`LLP 1229.005` D2.1)"
                            ),
                            span,
                        )
                        .with_fix(format!("replace `{sname}.atCapacity` with `{sname}.at_capacity`")),
                    );
                    Ty::Bool
                }
                "busy" => {
                    self.diags.push(
                        SlateDiag::new(
                            "H028",
                            format!(
                                "`{sname}.busy` is retired on `send`; use `{sname}.pending` or `{sname}.at_capacity` (`LLP 1229.005` D2.1)"
                            ),
                            span,
                        )
                        .with_fix(format!("replace `{sname}.busy` with `{sname}.pending`")),
                    );
                    Ty::Bool
                }
                "value" => {
                    self.diags.push(
                        SlateDiag::new(
                            "H028",
                            format!(
                                "`{sname}.value` is retired on `send`; use `{sname}.current` (`LLP 1229.005` D2.1)"
                            ),
                            span,
                        )
                        .with_fix(format!("replace `{sname}.value` with `{sname}.current`")),
                    );
                    Ty::Option(reply.clone())
                }
                _ => {
                    self.diags.push(SlateDiag::new(
                        "H025",
                        format!("unknown field `{field}` on `send` handle `{sname}`"),
                        span,
                    ));
                    Ty::Unit
                }
            };
        }

        let resolved = self.resolve_alias(bt);
        if optional {
            if let Ty::Option(inner) = resolved {
                let inner_ty = self.infer_field_access(base, &inner, field, false, span);
                return Ty::Option(Box::new(inner_ty));
            }
        }
        match (&resolved, field) {
            (Ty::Str, "scalars" | "utf8Bytes" | "utf16Length") => Ty::Int,
            (Ty::List(_), "length") => Ty::Int,
            (Ty::Record(fields), f) => {
                if let Some((_, t)) = fields.iter().find(|(k, _)| k == f) {
                    t.clone()
                } else {
                    self.diags.push(SlateDiag::new(
                        "H025",
                        format!("unknown field `{f}` on record type (`LLP 1229.005` D1.2)"),
                        span,
                    ));
                    Ty::Unit
                }
            }
            (Ty::Named(n), "message" | "code" | "status" | "kind") if n == "Failure" => {
                if field == "status" {
                    Ty::Int
                } else {
                    Ty::Str
                }
            }
            _ => Ty::Unit,
        }
    }

    fn infer_call_expr(&mut self, callee: &Expr, args: &[Expr], span: Span) -> Ty {
        if let Expr::Field { base, field, .. } = callee {
            let raw_bt = self.infer_expr_mode(base, None, true);
            if let Ty::Send(_, _) = &raw_bt {
                for a in args {
                    self.infer_expr(a, None);
                }
                let sname = match base.as_ref() {
                    Expr::Ident(n, _) => n.as_str(),
                    _ => "send",
                };
                return match field.as_str() {
                    "pending" | "ok" | "at_capacity" => Ty::Bool,
                    "atCapacity" => {
                        self.diags.push(
                            SlateDiag::new(
                                "H028",
                                format!(
                                    "`{sname}.atCapacity(...)` is renamed to `{sname}.at_capacity(...)` (`LLP 1229.005` D2.1)"
                                ),
                                span,
                            )
                            .with_fix(format!(
                                "replace `{sname}.atCapacity` with `{sname}.at_capacity`"
                            )),
                        );
                        Ty::Bool
                    }
                    _ => {
                        self.diags.push(SlateDiag::new(
                            "H025",
                            format!("unknown method `{field}` on `send` handle `{sname}`"),
                            span,
                        ));
                        Ty::Unit
                    }
                };
            }
            let effective_bt = match (&raw_bt, base.as_ref()) {
                (Ty::Load(inner), Expr::Ident(lname, _))
                    if self.loads.get(lname).is_some_and(|m| m.has_else) =>
                {
                    (**inner).clone()
                }
                _ => raw_bt,
            };
            let resolved_bt = self.resolve_alias(&effective_bt);
            if let Ty::List(elem) = &resolved_bt {
                if matches!(
                    field.as_str(),
                    "map" | "filter" | "sortBy" | "find" | "some" | "every"
                ) {
                    let mut lambda_ret = Ty::Unit;
                    for a in args {
                        if let Expr::Lambda { params, body, .. } = a {
                            let mut scope = BTreeMap::new();
                            if let Some(p0) = params.first() {
                                scope.insert(p0.clone(), (0, (**elem).clone()));
                            }
                            if let Some(p1) = params.get(1) {
                                scope.insert(p1.clone(), (1, Ty::Int));
                            }
                            for (i, pk) in params.iter().enumerate().skip(2) {
                                scope.insert(pk.clone(), (i as u32, Ty::Unit));
                            }
                            self.locals.push(scope);
                            lambda_ret = self.infer_expr(body, None);
                            self.locals.pop();
                            self.record_expr(lambda_ret.clone(), Resolution::Unresolved);
                        } else {
                            self.infer_expr(a, None);
                        }
                    }
                    return match field.as_str() {
                        "map" => Ty::List(Box::new(lambda_ret)),
                        "find" => Ty::Option(elem.clone()),
                        "some" | "every" => Ty::Bool,
                        "filter" | "sortBy" => Ty::List(elem.clone()),
                        _ => Ty::Unit,
                    };
                }
            }
            for a in args {
                self.infer_expr(a, None);
            }
            return match field.as_str() {
                "indexOf" | "lastIndexOf" => Ty::Int,
                "includes" | "startsWith" | "endsWith" | "isEmpty" | "some" | "every" => Ty::Bool,
                "trim" | "toLowerCase" | "toUpperCase" | "toString" | "toFixed" | "join"
                | "replace" | "padStart" | "padEnd" => Ty::Str,
                "slice" | "concat" | "filter" | "reverse" | "sortBy" => effective_bt,
                _ => Ty::Unit,
            };
        }

        let _ = self.infer_expr(callee, None);
        if let Expr::Ident(cname, _) = callee {
            if cname == "light-dark" {
                let mut arg_tys = Vec::with_capacity(args.len());
                for a in args {
                    arg_tys.push(self.infer_expr(a, Some(&Ty::Color)));
                }
                if args.len() != 2 {
                    self.diags.push(SlateDiag::new(
                        "H020",
                        format!(
                            "`light-dark(...)` expects exactly 2 `Color` arguments, found {}",
                            args.len()
                        ),
                        span,
                    ));
                } else {
                    for (idx, (at, aexpr)) in arg_tys.iter().zip(args).enumerate() {
                        if !matches!(at, Ty::Color | Ty::Hole) {
                            self.diags.push(SlateDiag::new(
                                "H020",
                                format!(
                                    "`light-dark(...)` argument {} must be a `Color` literal or expression, got `{at:?}` (`LLP 1229.005` D4.4)",
                                    idx + 1
                                ),
                                aexpr.span(),
                            ));
                        }
                    }
                }
                return Ty::Color;
            }
            if let Some((param_tys, ret_ty)) = self.fns.get(cname).cloned() {
                let mut arg_tys = Vec::with_capacity(args.len());
                for (i, a) in args.iter().enumerate() {
                    arg_tys.push(self.infer_expr(a, param_tys.get(i)));
                }
                for (pt, (at, aexpr)) in param_tys.iter().zip(arg_tys.iter().zip(args)) {
                    self.check_type_compat(pt, at, aexpr.span(), &format!("call `{cname}`"));
                }
                return ret_ty;
            }
            let mut arg_tys = Vec::with_capacity(args.len());
            for a in args {
                arg_tys.push(self.infer_expr(a, None));
            }
            return match cname.as_str() {
                "IntToFloat" | "performanceNow" | "parseNumber" | "sin" | "cos" | "round"
                | "floor" | "ceil" => Ty::Float,
                "truncToInt" | "roundToInt" | "floorToInt" | "indexOf" | "lastIndexOf" => Ty::Int,
                "Color" | "alpha" => Ty::Color,
                "trim" | "t" | "formatId" | "toLowerCase" | "toUpperCase" | "toString"
                | "toFixed" | "join" => Ty::Str,
                "isEmpty" | "includes" | "startsWith" | "endsWith" => Ty::Bool,
                "clamp" | "min" | "max" | "abs" | "slice" => {
                    arg_tys.first().cloned().unwrap_or(Ty::Int)
                }
                s if s.starts_with("parseId<") => {
                    let inner = s.trim_start_matches("parseId<").trim_end_matches('>');
                    let mut parts = inner.split(',');
                    let brand = parts.next().unwrap_or("").trim();
                    let carrier = parts.next().unwrap_or("string").trim();
                    Ty::Id(format!("{brand}:{carrier}"))
                }
                _ => Ty::Unit,
            };
        }
        for a in args {
            self.infer_expr(a, None);
        }
        Ty::Unit
    }
}

fn levenshtein(a: &str, b: &str) -> usize {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=bc.len()).collect();
    let mut curr = vec![0usize; bc.len() + 1];
    for (i, &ca) in ac.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in bc.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[bc.len()]
}
