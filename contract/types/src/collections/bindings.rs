//! Authored binders that can shadow a component's write status names.

use super::{Collections, TypeError};
use contract_syntax::{Component, Expr, Node, PropertyForm, Span, Stmt};

impl Collections {
    pub(super) fn check_bindings(&self, component: &Component) -> Result<(), TypeError> {
        let Some(results) = self.results.get(&component.span) else {
            return Ok(());
        };
        let binding = |name: &str, at: Span, action: Option<Span>| {
            let Some(&site) = results.get(name).filter(|s| s.source_id == at.source_id) else {
                return Ok(());
            };
            let write = &self.writes[&site];
            let (span, message) = if action == Some(write.action) {
                (
                    write.result.as_ref().unwrap().1,
                    format!(
                        "`{name}` is already visible here; choose a distinct write result name"
                    ),
                )
            } else {
                (
                    at,
                    format!(
                        "`{name}` already names a write at {site}; choose a distinct local name"
                    ),
                )
            };
            Err(TypeError {
                id: "type-write-result-name",
                message,
                span,
            })
        };
        let named = |at| self.names.get(&at).copied().unwrap_or(at);
        let expression = |expr: &Expr| {
            for expr in expr.walk() {
                match expr {
                    Expr::Match { var, .. } => binding(var, named(expr.span()), None)?,
                    Expr::EnumMatch { arms, .. } => {
                        for arm in arms {
                            for name in arm
                                .pattern
                                .bindings()
                                .iter()
                                .filter(|name| name.as_str() != "_")
                            {
                                binding(name, arm.span, None)?;
                            }
                        }
                    }
                    Expr::Arrow { params, .. } => {
                        for name in params {
                            binding(name, expr.span(), None)?;
                        }
                    }
                    _ => {}
                }
            }
            Ok(())
        };
        let check = |name: &str, at: Span| binding(name, at, None);
        for action in &component.actions {
            for param in &action.params {
                binding(&param.name, param.span, Some(action.span))?;
            }
            for req in &action.requires {
                expression(&req.expr)?;
            }
            statements(&action.body, &check, &expression, named)?;
        }
        for node in Node::walk(&component.view) {
            match node {
                Node::Each {
                    var, index, span, ..
                } => {
                    let at = named(*span);
                    if let Some(index) = index {
                        check(var, named(at))?;
                        check(index, at)?;
                    } else {
                        check(var, at)?;
                    }
                }
                Node::Match { some, span, .. } => check(&some.0, named(*span))?,
                Node::MatchArms { arms, .. } => {
                    for arm in arms {
                        for name in arm.pattern.bindings().iter().filter(|n| n.as_str() != "_") {
                            check(name, arm.span)?;
                        }
                    }
                }
                Node::Let { name, span, .. } => check(name, *span)?,
                _ => {}
            }
            for expr in node.exprs() {
                expression(expr)?;
            }
        }
        for resource in &component.resources {
            if let Some(each) = &resource.each {
                check(&each.item, named(each.span))?;
                for expr in std::iter::once(&each.list).chain(&each.key) {
                    expression(expr)?;
                }
            }
            if let Some(pages) = &resource.pages {
                check(&pages.cursor, pages.span)?;
                check(&pages.page, pages.span)?;
                if let Some(prev) = &pages.prev {
                    check(prev, pages.span)?;
                }
                expression(&pages.next)?;
            }
            let fallback = resource.placeholder.iter().flat_map(|p| &p.args);
            for expr in resource.args.iter().chain(&resource.gate).chain(fallback) {
                expression(expr)?;
            }
        }
        let bindings = component
            .states
            .iter()
            .chain(&component.derives)
            .chain(&component.provides);
        for expr in bindings
            .map(|b| &b.expr)
            .chain(component.requires.iter().map(|r| &r.expr))
        {
            expression(expr)?;
        }
        for task in &component.tasks {
            let options = task.options.iter().map(|(_, expr, _)| expr);
            for expr in std::iter::once(&task.timer.0)
                .chain(&task.gate)
                .chain(&task.key)
                .chain(options)
            {
                expression(expr)?;
            }
        }
        for sequence in &component.sequences {
            let options = sequence.options.iter().map(|(_, expr, _)| expr);
            for expr in std::iter::once(&sequence.tracks)
                .chain(&sequence.gate)
                .chain(&sequence.key)
                .chain(options)
            {
                expression(expr)?;
            }
        }
        for line in component
            .properties
            .iter()
            .flat_map(|property| &property.lines)
        {
            if let PropertyForm::Expr(expr) = &line.form {
                expression(expr)?;
            }
        }
        Ok(())
    }
}

fn statements(
    stmts: &[Stmt],
    binding: &impl Fn(&str, Span) -> Result<(), TypeError>,
    expression: &impl Fn(&Expr) -> Result<(), TypeError>,
    named: impl Fn(Span) -> Span + Copy,
) -> Result<(), TypeError> {
    for stmt in stmts {
        match stmt {
            Stmt::Let { name, expr, span } => {
                binding(name, *span)?;
                expression(expr)?;
            }
            Stmt::Assign { expr, .. } => expression(expr)?,
            Stmt::Command { args, .. } | Stmt::Send { args, .. } | Stmt::Call { args, .. } => {
                for expr in args {
                    expression(expr)?;
                }
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                expression(cond)?;
                statements(then, binding, expression, named)?;
                statements(otherwise, binding, expression, named)?;
            }
            Stmt::Match {
                subject,
                some,
                none,
                span,
            } => {
                expression(subject)?;
                binding(&some.0, named(*span))?;
                statements(&some.1, binding, expression, named)?;
                statements(none, binding, expression, named)?;
            }
            Stmt::MatchArms {
                subject,
                outcome,
                arms,
                ..
            } => {
                expression(subject)?;
                if let Some(o) = outcome {
                    if let Some(g) = &o.gate {
                        expression(g)?;
                    }
                }
                for arm in arms {
                    for name in arm.pattern.bindings().iter().filter(|n| n.as_str() != "_") {
                        binding(name, arm.span)?;
                    }
                    statements(&arm.body, binding, expression, named)?;
                }
            }
            Stmt::Refresh { .. } | Stmt::More { .. } | Stmt::Retry { .. } => {}
        }
    }
    Ok(())
}
