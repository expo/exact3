use super::*;
use exact_js_vm_api::BuiltinUnit::*;
use oxc_ast::{ast::*, AstKind};
use oxc_span::{GetSpan, Span};
fn unit(n: &str) -> u32 {
    if matches!(n, "BigInt64Array" | "BigUint64Array") {
        return TypedArrays as u32 | BigInt as u32;
    }
    (match n {
        "RegExp" => RegExp,
        "ArrayBuffer" | "SharedArrayBuffer" | "DataView" | "Int8Array" | "Uint8Array"
        | "Uint8ClampedArray" | "Int16Array" | "Uint16Array" | "Int32Array" | "Uint32Array"
        | "Float16Array" | "Float32Array" | "Float64Array" => TypedArrays,
        "Proxy" | "Reflect" => Proxy,
        "Intl" => Intl,
        "BigInt" => BigInt,
        "WeakRef" | "FinalizationRegistry" => WeakRef,
        "structuredClone" => StructuredClone,
        _ => Core,
    }) as u32
}
fn property(n: &str, o: &Options) -> u32 {
    match n {
        "match" | "matchAll" | "search" => RegExp as u32,
        "normalize" => Normalize as u32,
        "getBigInt64" | "getBigUint64" | "setBigInt64" | "setBigUint64" => {
            BigInt as u32 | TypedArrays as u32
        }
        "toLocaleString" | "localeCompare" if o.declared_locales => Intl as u32,
        _ => 0,
    }
}
fn property_escape(source: &str) -> bool {
    let mut bytes = source.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'\\' && matches!(bytes.next(), Some(b'p' | b'P')) {
            return true;
        }
    }
    false
}

fn constructor_properties<'a>(span: Span, parents: impl Iterator<Item = AstKind<'a>>) -> u32 {
    let (pattern, flags) = match parents
        .filter(|p| {
            !matches!(
                p,
                AstKind::ParenthesizedExpression(_)
                    | AstKind::TSAsExpression(_)
                    | AstKind::TSNonNullExpression(_)
            )
        })
        .next()
    {
        Some(AstKind::CallExpression(call))
            if call.callee.get_inner_expression().span() == span =>
        {
            (call.arguments.first(), call.arguments.get(1))
        }
        Some(AstKind::NewExpression(call)) if call.callee.get_inner_expression().span() == span => {
            (call.arguments.first(), call.arguments.get(1))
        }
        _ => return RegExpProperties as u32,
    };
    let text = |arg: &'a Argument<'a>| match arg.as_expression()?.get_inner_expression() {
        Expression::StringLiteral(s) => Some(s.value.as_str()),
        _ => None,
    };
    if pattern.is_none()
        || pattern.and_then(text).is_some_and(|p| !property_escape(p))
        || flags.and_then(text).is_some_and(|f| !f.contains('u'))
        || flags.is_none() && pattern.and_then(text).is_some()
    {
        0
    } else {
        RegExpProperties as u32
    }
}

pub(crate) fn host(n: &str) -> bool {
    matches!(
        n,
        "window"
            | "document"
            | "process"
            | "Deno"
            | "Bun"
            | "module"
            | "exports"
            | "require"
            | "__dirname"
            | "__filename"
            | "navigator"
            | "location"
            | "localStorage"
            | "sessionStorage"
            | "XMLHttpRequest"
            | "self"
            | "global"
            | "Buffer"
            | "HTMLElement"
            | "Worker"
            | "indexedDB"
    )
}
fn global<'a>(x: &'a Expression, s: &Semantic) -> Option<&'a str> {
    if let Expression::Identifier(id) = x.get_inner_expression() {
        let r = s.scoping().get_reference(id.reference_id.get()?);
        if r.symbol_id().is_none() {
            return Some(id.name.as_str());
        }
    }
    None
}
fn member<'a>(x: &'a Expression, s: &Semantic) -> Option<&'a str> {
    if let Expression::StaticMemberExpression(m) = x.get_inner_expression() {
        if global(&m.object, s) == Some("globalThis") {
            return Some(m.property.name.as_str());
        }
    }
    None
}
// Recognize only predicates whose selected arm implies presence.
fn probe<'a>(x: &'a Expression, s: &Semantic) -> Option<(&'a str, bool)> {
    match x.get_inner_expression() {
        Expression::BinaryExpression(b) => {
            let op = b.operator.as_str();
            if op == "in" && global(&b.right, s) == Some("globalThis") {
                if let Expression::StringLiteral(k) = b.left.get_inner_expression() {
                    return Some((k.value.as_str(), true));
                }
            }
            if !matches!(op, "==" | "===" | "!=" | "!==") {
                return None;
            }
            for (left, right) in [(&b.left, &b.right), (&b.right, &b.left)] {
                if let Expression::UnaryExpression(u) = left.get_inner_expression() {
                    if u.operator.as_str() == "typeof" {
                        if let Expression::StringLiteral(tag) = right.get_inner_expression() {
                            let equal = op.starts_with('=');
                            return Some((
                                global(&u.argument, s)?,
                                if tag.value == "undefined" {
                                    !equal
                                } else {
                                    equal
                                },
                            ));
                        }
                    }
                }
                if let Some(n) = member(left, s) {
                    if (matches!(right.get_inner_expression(), Expression::NullLiteral(_))
                        && matches!(op, "!=" | "=="))
                        || global(right, s) == Some("undefined")
                    {
                        return Some((n, op.starts_with('!')));
                    }
                }
            }
            None
        }
        Expression::CallExpression(c)
            if global(&c.callee, s) == Some("Boolean") && c.arguments.len() == 1 =>
        {
            Some((member(c.arguments[0].as_expression()?, s)?, true))
        }
        Expression::StaticMemberExpression(_) => Some((member(x, s)?, true)),
        Expression::UnaryExpression(u) if u.operator.as_str() == "!" => {
            probe(&u.argument, s).map(|(n, b)| (n, !b))
        }
        _ => None,
    }
}
fn implies(test: &Expression, n: &str, truth: bool, s: &Semantic) -> bool {
    implied(test, n, truth, s, 0)
}
fn implied(test: &Expression, n: &str, truth: bool, s: &Semantic, depth: u8) -> bool {
    if depth >= 24 {
        return false;
    }
    match test.get_inner_expression() {
        Expression::LogicalExpression(l)
            if (truth && l.operator.as_str() == "&&")
                || (!truth && l.operator.as_str() == "||") =>
        {
            implied(&l.left, n, truth, s, depth + 1) || implied(&l.right, n, truth, s, depth + 1)
        }
        Expression::Identifier(i) => {
            let Some(sym) = i
                .reference_id
                .get()
                .and_then(|r| s.scoping().get_reference(r).symbol_id())
            else {
                return false;
            };
            s.scoping().symbol_flags(sym).is_const_variable()
                && matches!(s.nodes().kind(s.scoping().symbol_declaration(sym)), AstKind::VariableDeclarator(v) if matches!(v.id,BindingPattern::BindingIdentifier(_)) && v.init.as_ref().is_some_and(|x|implied(x,n,truth,s,depth+1)))
        }
        Expression::UnaryExpression(u) if u.operator.as_str() == "!" => {
            implied(&u.argument, n, !truth, s, depth + 1)
        }
        _ => probe(test, s) == Some((n, truth)),
    }
}
fn guarded<'a>(
    n: &str,
    span: Span,
    parents: impl Iterator<Item = AstKind<'a>>,
    s: &Semantic,
) -> bool {
    for p in parents {
        let contains = |v: Span| v.start <= span.start && span.end <= v.end;
        let direct =
            |x: &Expression| x.get_inner_expression().span() == span && member(x, s) == Some(n);
        match p {
            AstKind::IfStatement(i) if direct(&i.test) => return true,
            AstKind::ConditionalExpression(i) if direct(&i.test) => return true,
            AstKind::LogicalExpression(l) if direct(&l.left) || direct(&l.right) => return true,
            AstKind::UnaryExpression(u)
                if u.operator.as_str() == "typeof"
                    && u.argument.get_inner_expression().span() == span =>
            {
                return true;
            }
            AstKind::BinaryExpression(b)
                if [&b.left, &b.right]
                    .iter()
                    .any(|e| member(e, s) == Some(n) && contains(e.span()))
                    && matches!(b.operator.as_str(), "==" | "===" | "!=" | "!==")
                    && [&b.left, &b.right].iter().any(|e| {
                        matches!(e.get_inner_expression(), Expression::NullLiteral(_))
                            || global(e, s) == Some("undefined")
                    }) =>
            {
                return true;
            }
            AstKind::CallExpression(c)
                if global(&c.callee, s) == Some("Boolean")
                    && c.arguments.len() == 1
                    && c.arguments[0]
                        .as_expression()
                        .is_some_and(|e| member(e, s) == Some(n)) =>
            {
                return true;
            }
            AstKind::IfStatement(i) => {
                if contains(i.consequent.span()) && implies(&i.test, n, true, s)
                    || i.alternate.as_ref().is_some_and(|a| contains(a.span()))
                        && implies(&i.test, n, false, s)
                {
                    return true;
                }
            }
            AstKind::ConditionalExpression(i) => {
                if contains(i.consequent.span()) && implies(&i.test, n, true, s)
                    || contains(i.alternate.span()) && implies(&i.test, n, false, s)
                {
                    return true;
                }
            }
            AstKind::LogicalExpression(l)
                if contains(l.right.span())
                    && matches!(l.operator.as_str(), "&&" | "||")
                    && implies(&l.left, n, l.operator.as_str() == "&&", s) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}
// A realm without BigInt cannot produce a BigInt operand. A type-dispatched
// arm can use that optional unit if no preceding arm can enter it directly.
fn type_dispatched_bigint<'a>(span: Span, ancestors: impl Iterator<Item = AstKind<'a>>) -> bool {
    for ancestor in ancestors {
        let switch = match ancestor {
            AstKind::SwitchStatement(switch) => switch,
            // A declaration in the switch can have callers outside its arm.
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => return false,
            _ => continue,
        };
        if !matches!(switch.discriminant.get_inner_expression(),
            Expression::UnaryExpression(u) if u.operator.as_str() == "typeof")
        {
            continue;
        }
        for (i, case) in switch.cases.iter().enumerate() {
            let is_bigint = case.test.as_ref().is_some_and(|test| {
                matches!(test.get_inner_expression(), Expression::StringLiteral(tag) if tag.value == "bigint")
            });
            let in_body = case.consequent.iter().any(|stmt| {
                let body = stmt.span();
                body.start <= span.start && span.end <= body.end
            });
            let no_fallthrough = i == 0
                || matches!(
                    switch.cases[i - 1].consequent.last(),
                    Some(Statement::BreakStatement(b)) if b.label.is_none()
                );
            if is_bigint && in_body && no_fallthrough {
                return true;
            }
        }
    }
    false
}
fn restricted(obj: &Expression, name: &str, s: &Semantic) -> bool {
    if name == "callee" && obj.is_specific_id("arguments") {
        return true;
    }
    name == "caller"
        && obj
            .get_inner_expression()
            .as_member_expression()
            .is_some_and(|m| {
                m.static_property_name() == Some("prototype")
                    && global(m.object(), s) == Some("Function")
            })
}
fn known_index_or_symbol(x: &Expression, s: &Semantic, depth: u32) -> bool {
    match x.get_inner_expression() {
        Expression::NumericLiteral(n) => n.value.fract() == 0.,
        Expression::CallExpression(c) => {
            global(&c.callee, s) == Some("Symbol")
                || matches!(c.callee.get_inner_expression(),Expression::StaticMemberExpression(m) if global(&m.object,s)==Some("Symbol") && m.property.name=="for")
        }
        Expression::StaticMemberExpression(m) => {
            global(&m.object, s) == Some("Symbol")
                && matches!(
                    m.property.name.as_str(),
                    "iterator"
                        | "asyncIterator"
                        | "hasInstance"
                        | "isConcatSpreadable"
                        | "match"
                        | "matchAll"
                        | "replace"
                        | "search"
                        | "species"
                        | "split"
                        | "toPrimitive"
                        | "toStringTag"
                        | "unscopables"
                )
        }
        Expression::Identifier(i) if depth < 16 => {
            let Some(sym) = i
                .reference_id
                .get()
                .and_then(|r| s.scoping().get_reference(r).symbol_id())
            else {
                return false;
            };
            if !s.scoping().symbol_flags(sym).is_const_variable() {
                return false;
            }
            matches!(s.nodes().kind(s.scoping().symbol_declaration(sym)),AstKind::VariableDeclarator(v)
                if matches!(&v.id,BindingPattern::BindingIdentifier(_)) && v.init.as_ref().is_some_and(|x|known_index_or_symbol(x,s,depth+1)))
        }
        _ => false,
    }
}
pub(super) fn check(s: &Semantic, o: &Options, errors: &mut Vec<Diagnostic>) -> Analysis {
    let mut units = Core as u32;
    let mut eval_sites = vec![];
    for (id, node) in s.nodes().iter_enumerated() {
        let mut absent = None;
        let span = node.span();
        let mut refuse =
            |code, msg: &str, sp: Span| errors.push(Diagnostic::new(code, msg, sp.into()));
        let callee = match node.kind() {
            AstKind::CallExpression(c) => Some(&c.callee),
            AstKind::NewExpression(c) => Some(&c.callee),
            _ => None,
        };
        if let Some(n) = callee.and_then(|c| global(c, s).or_else(|| member(c, s))) {
            if DYNAMIC_FUNCTIONS.contains(&n) {
                eval_sites.push(Diagnostic::new(
                    "e6.eval-site",
                    format!("{n} throws EvalError when called"),
                    span.into(),
                ));
            }
            if o.byte_host_ops.iter().any(|op| op == n) {
                units |= TypedArrays as u32;
            }
        }
        match node.kind() {
            AstKind::WithStatement(w) => refuse(
                "e6.with-statement",
                "Use explicit property access instead of a with statement",
                Span::new(w.span.start, w.span.start + 4),
            ),
            AstKind::ImportExpression(i)
                if !matches!(
                    i.source.get_inner_expression(),
                    Expression::StringLiteral(_)
                ) =>
            {
                refuse(
                    "e6.computed-dynamic-import",
                    "Use a literal module specifier",
                    i.source.span(),
                )
            }
            AstKind::BindingProperty(p) => {
                if let Some(name) = p
                    .key
                    .static_name()
                    .filter(|_| !p.computed || matches!(p.key, PropertyKey::StringLiteral(_)))
                {
                    units |= property(&name, o);
                    if let Some(AstKind::VariableDeclarator(v)) =
                        s.nodes().ancestor_kinds(id).nth(1)
                    {
                        if v.init.as_ref().and_then(|x| global(x, s)) == Some("globalThis") {
                            units |= unit(&name);
                            if host(&name) {
                                refuse(
                                    "e6.unguarded-host-global",
                                    &format!(
                                        "Guard the absent host global {name} before destructuring"
                                    ),
                                    p.key.span(),
                                );
                            }
                        }
                    }
                }
            }
            AstKind::RegExpLiteral(r) => {
                units |= RegExp as u32;
                if r.regex.flags.to_string().contains('u')
                    && property_escape(r.regex.pattern.text.as_str())
                {
                    units |= RegExpProperties as u32;
                }
            }
            AstKind::BigIntLiteral(_) => units |= BigInt as u32,
            AstKind::IdentifierReference(i) => {
                let Some(reference) = i.reference_id.get() else {
                    continue;
                };
                let r = s.scoping().get_reference(reference);
                if r.symbol_id().is_some() || r.flags().is_type_only() {
                    continue;
                }
                let n = i.name.as_str();
                if n != "BigInt" || !type_dispatched_bigint(span, s.nodes().ancestor_kinds(id)) {
                    units |= unit(n);
                }
                if n == "RegExp" {
                    units |= constructor_properties(span, s.nodes().ancestor_kinds(id));
                }
                if host(n) {
                    absent = Some(n);
                }
                if n == "Atomics" {
                    refuse("e6.shared-memory", "Use realm-local storage", span);
                }
            }
            AstKind::StaticMemberExpression(m) => {
                let n = m.property.name.as_str();
                units |= property(n, o);
                if global(&m.object, s) == Some("Symbol")
                    && matches!(n, "replace" | "split" | "species")
                {
                    units |= RegExp as u32;
                }
                if global(&m.object, s) == Some("globalThis") {
                    units |= unit(n);
                    if n == "RegExp" {
                        units |= constructor_properties(span, s.nodes().ancestor_kinds(id));
                    }
                    if host(n) {
                        absent = Some(n);
                    }
                }
                if restricted(&m.object, n, s) {
                    refuse(
                        "e6.strict-member",
                        "Remove the restricted function property read",
                        span,
                    );
                }
            }
            AstKind::ComputedMemberExpression(m) => {
                let is_global = global(&m.object, s) == Some("globalThis");
                match m.expression.get_inner_expression() {
                    Expression::StringLiteral(k) => {
                        if restricted(&m.object, k.value.as_str(), s) {
                            refuse(
                                "e6.strict-member",
                                "Remove the restricted function property read",
                                span,
                            );
                        }
                        units |= property(k.value.as_str(), o);
                        if global(&m.object, s) == Some("Symbol")
                            && matches!(k.value.as_str(), "replace" | "split" | "species")
                        {
                            units |= RegExp as u32;
                        }
                        if is_global {
                            units |= unit(k.value.as_str());
                            if k.value.as_str() == "RegExp" {
                                units |= constructor_properties(span, s.nodes().ancestor_kinds(id));
                            }
                        }
                    }
                    key if known_index_or_symbol(key, s, 0) => {}
                    _ if is_global => {
                        units |= o
                            .computed_global_units
                            .unwrap_or(511 | RegExpProperties as u32)
                    }
                    _ if matches!(s.nodes().ancestor_kinds(id).find(|p|!matches!(p,AstKind::ParenthesizedExpression(_)|AstKind::TSAsExpression(_)|AstKind::TSNonNullExpression(_))),Some(AstKind::CallExpression(c)) if c.callee.get_inner_expression().span()==span) => {
                        units |= RegExp as u32 | Normalize as u32 | property("localeCompare", o)
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        if let Some(n) = absent {
            if !guarded(n, span, s.nodes().ancestor_kinds(id), s) {
                refuse(
                    "e6.unguarded-host-global",
                    &format!("Guard the absent host global {n} before use"),
                    span,
                );
            }
        }
    }
    Analysis {
        required_units: units,
        eval_sites,
    }
}
