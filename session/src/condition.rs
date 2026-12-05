//! Compiler admission for state waits; the engine evaluates the resulting bytecode.
use crate::api::Until;
use contract_syntax::{BinOp, Expr, Lexer, TokenKind};
use std::path::Path;

pub fn compile(app: &Path, expression: &str) -> Result<Until, String> {
    compile_checked(app, expression, true)
}

fn compile_checked(app: &Path, expression: &str, boolean: bool) -> Result<Until, String> {
    let path = app.join("app.contract");
    let source = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    // Parse the one expression first, so it cannot introduce declarations.
    let probe =
        format!("component Probe\n  derive observation = {expression}\n  view\n    text \"\"\n");
    let file = contract_syntax::parse(&probe).map_err(|e| e.to_string())?;
    let root = &file.components[0];
    if root.derives.len() != 1 || !root.states.is_empty() || root.view.len() != 1 {
        return Err("give one Contract expression".into());
    }
    let mut expressions = vec![expression.to_string()];
    if let Expr::Binary(
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge,
        _,
        _,
        _,
    ) = &root.derives[0].expr
    {
        expressions.extend(operands(expression)?);
    }
    let parsed = contract_syntax::parse(&source).map_err(|e| e.to_string())?;
    let next = parsed
        .components
        .get(1)
        .map(|c| c.span.line as usize - 1)
        .unwrap_or(source.lines().count());
    let offset = source
        .split_inclusive('\n')
        .take(next)
        .map(str::len)
        .sum::<usize>();
    let mut names = vec![];
    let mut declarations = String::from("\n");
    for (i, expr) in expressions.iter().enumerate() {
        let name = format!("sessionWaitObservation{i}");
        if source.contains(&name) {
            return Err(format!("reserved observation name `{name}`; rename it"));
        }
        declarations += &format!("  derive {name} = {expr}\n");
        names.push(name);
    }
    let augmented = format!("{}{}{}", &source[..offset], declarations, &source[offset..]);
    let plan = contract::compile_path_source(&path, &augmented).map_err(|e| e.to_string())?;
    let derive = plan
        .derives
        .iter()
        .find(|d| plan.str(d.name) == names[0])
        .ok_or("compiler omitted the state expression")?;
    let kind = plan.type_(derive.ty).kind;
    if boolean && kind != exact_plan::TypeKind::Bool {
        return Err(format!(
            "state expression `{expression}` must be boolean; has {}",
            format!("{kind:?}").to_lowercase()
        ));
    }
    let schema = exact_engine_api::host_seams::persist::state_schema(&plan)?;
    let plan = plan.encode();
    let paths = crate::observed::paths(&plan, &names)?;
    Ok(Until::State {
        expression: expression.into(),
        read: exact_session_host::StateRead { paths, schema },
        plan,
        names,
    })
}

// The parser identifies the comparison; its lexer's ranges retain whole operands.
fn operands(mut source: &str) -> Result<[String; 2], String> {
    source = source.trim();
    if source.contains('\n') {
        return Err("give a single-line state expression".into());
    }
    loop {
        let tokens = Lexer::tokenize(source, 1).map_err(|e| e.message)?;
        let mut depth = 0;
        let mut split = None;
        let mut outer_end = None;
        for token in &tokens {
            let TokenKind::Punct(punct) = token.kind else {
                continue;
            };
            match punct {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => {
                    depth -= 1;
                    if depth == 0 && outer_end.is_none() {
                        outer_end = Some(token.span.col as usize - 1);
                    }
                }
                "==" | "!=" | "<" | "<=" | ">" | ">="
                    if split.is_none_or(|(at, _, _)| depth <= at) =>
                {
                    split = Some((
                        depth,
                        token.span.col as usize - 1,
                        token.span.end_col as usize - 1,
                    ))
                }
                _ => {}
            }
        }
        if source.starts_with('(') && outer_end == Some(source.len() - 1) {
            source = source[1..source.len() - 1].trim();
            continue;
        }
        let (_, start, end) = split.ok_or("compiler comparison has no operator range")?;
        return Ok([source[..start].trim().into(), source[end..].trim().into()]);
    }
}

/// Whether the expression holds over a host's (or the session engine's) answer for its
/// paths: what satisfied it, or the last value seen.
pub fn evaluate(until: &Until, answer: Result<Vec<String>, String>) -> Result<String, String> {
    let Until::State { expression, .. } = until else {
        return Err("not a state wait".into());
    };
    observation(expression, values(until, answer)?)
}

/// The expression and its operands evaluated over an answer; a refusal names its cause.
pub fn values(until: &Until, answer: Result<Vec<String>, String>) -> Result<Vec<String>, String> {
    let Until::State {
        expression,
        plan,
        names,
        read,
    } = until
    else {
        return Err("not a state wait".into());
    };
    answer
        .and_then(|values| crate::observed::observed(plan, names, &read.paths, &values))
        .map_err(|e| format!("state expression `{expression}`: {e}"))
}

pub fn observation(expression: &str, values: Vec<String>) -> Result<String, String> {
    let value = values
        .first()
        .ok_or_else(|| format!("`{expression}` has no last value"))?;
    let mut seen = format!("`{expression}` = {value}");
    if values.len() == 3 {
        seen += &format!("; left = {}; right = {}", values[1], values[2]);
    }
    match value.as_str() {
        "true" => Ok(seen),
        _ => Err(seen),
    }
}

pub fn presented(
    engine: u64,
    applied: u64,
    presented: u64,
    wanted: u64,
    hostless: bool,
) -> Result<String, String> {
    let mut seen = format!(
        "revisions engine {engine} applied {applied} presented {presented}; wanted {wanted}"
    );
    if hostless {
        seen += "; presented equals applied on the session's engine";
    }
    if presented >= wanted {
        Ok(seen)
    } else {
        Err(seen)
    }
}

#[cfg(test)]
#[path = "condition_tests.rs"]
mod tests;
