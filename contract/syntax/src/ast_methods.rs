//! Helper methods on [`Action`] and [`Expr`], kept out of `ast.rs` to stay under the line cap.

use super::{Action, Effect, Expr, Span, Stmt};
use std::num::NonZeroU32;

impl Action {
    /// Every slot the body assigns, sends, or cancels, through every branch of its
    /// `if`s and `match`es, in statement order with repeats. An action's
    /// effects are inferred, never declared (LLP 1035.005.000 D1).
    pub fn effects(&self) -> Vec<Effect<'_>> {
        fn walk<'a>(stmts: &'a [Stmt], call: Option<(&'a str, Span)>, out: &mut Vec<Effect<'a>>) {
            for stmt in stmts {
                match stmt {
                    Stmt::Assign { target, span, .. } => out.push(Effect {
                        target,
                        span: *span,
                        send: false,
                        call,
                    }),
                    Stmt::Send { target, span, .. } => out.push(Effect {
                        target,
                        span: *span,
                        send: true,
                        call,
                    }),
                    Stmt::Command { name, args, span } if name == crate::CANCEL_CMD => {
                        if let Some(Expr::Ident(target, _)) = args.first() {
                            out.push(Effect {
                                target,
                                span: *span,
                                send: false,
                                call,
                            });
                        }
                    }
                    Stmt::If {
                        then, otherwise, ..
                    } => {
                        walk(then, call, out);
                        walk(otherwise, call, out);
                    }
                    Stmt::Match { some, none, .. } => {
                        walk(&some.1, call, out);
                        walk(none, call, out);
                    }
                    Stmt::Call {
                        action, body, span, ..
                    } => walk(body, call.or(Some((action, *span))), out),
                    Stmt::Command { .. } | Stmt::Refresh { .. } | Stmt::Let { .. } => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.body, None, &mut out);
        out
    }
}

impl Expr {
    pub(crate) fn expression_id(&self) -> Option<NonZeroU32> {
        match self {
            Self::Typed(..) => None,
            _ => self.site().expression,
        }
    }

    /// The existing token range used by diagnostics and source identities.
    pub fn span(&self) -> Span {
        self.site().token()
    }

    pub(crate) fn mark_expression(&mut self, id: NonZeroU32) {
        match self {
            Expr::Number(_, s)
            | Expr::Str(_, s)
            | Expr::Template(_, s)
            | Expr::Bool(_, s)
            | Expr::None(s)
            | Expr::List(_, s)
            | Expr::Some(_, s)
            | Expr::Ident(_, s)
            | Expr::Member(_, _, s)
            | Expr::Call(_, _, s)
            | Expr::NamedArg(_, _, s)
            | Expr::Unary(_, _, s)
            | Expr::Binary(_, _, _, s)
            | Expr::Ternary(_, _, _, s)
            | Expr::Match { span: s, .. }
            | Expr::ParseId { span: s, .. }
            | Expr::EnumVariant { span: s, .. }
            | Expr::EnumMatch { span: s, .. }
            | Expr::Arrow { span: s, .. }
            | Expr::Let { span: s, .. } => s.expression = Some(id),
            Expr::Typed(..) => {
                unreachable!("the parser emits authored expressions")
            }
        }
    }

    pub(crate) fn site(&self) -> &Span {
        match self {
            Expr::Number(_, s)
            | Expr::Str(_, s)
            | Expr::Template(_, s)
            | Expr::Bool(_, s)
            | Expr::None(s)
            | Expr::List(_, s)
            | Expr::Some(_, s)
            | Expr::Ident(_, s)
            | Expr::Member(_, _, s)
            | Expr::Call(_, _, s)
            | Expr::NamedArg(_, _, s)
            | Expr::Unary(_, _, s)
            | Expr::Binary(_, _, _, s)
            | Expr::Ternary(_, _, _, s)
            | Expr::Match { span: s, .. }
            | Expr::ParseId { span: s, .. }
            | Expr::EnumVariant { span: s, .. }
            | Expr::EnumMatch { span: s, .. }
            | Expr::Arrow { span: s, .. }
            | Expr::Let { span: s, .. }
            | Expr::Typed(_, _, s) => s,
        }
    }
}
