use super::*;
use exact_js_vm_api::BuiltinUnit::*;
use oxc_ast::{ast::*, AstKind};
use oxc_span::{GetSpan, Span};
fn unit(n: &str, o: &Options) -> u32 {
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
        | (exact_js_vm_api::platform::unit_for_global(n) & o.platform_units)
}
pub(super) fn expression_parents<'a>(
    ancestors: impl Iterator<Item = AstKind<'a>>,
) -> impl Iterator<Item = AstKind<'a>> {
    ancestors.filter(|p| {
        !matches!(
            p,
            AstKind::ParenthesizedExpression(_)
                | AstKind::ChainExpression(_)
                | AstKind::TSNonNullExpression(_)
                | AstKind::TSAsExpression(_)
                | AstKind::TSTypeAssertion(_)
                | AstKind::TSSatisfiesExpression(_)
        )
    })
}

pub(super) fn typeof_operand<'a>(ancestors: impl Iterator<Item = AstKind<'a>>) -> bool {
    matches!(expression_parents(ancestors).next(), Some(AstKind::UnaryExpression(u)) if u.operator.as_str() == "typeof")
}

fn read_unit<'a>(
    name: &str,
    options: &Options,
    ancestors: impl Iterator<Item = AstKind<'a>>,
) -> u32 {
    let reach = unit(name, options);
    if reach & exact_js_vm_api::platform::AUTHOR_UNITS != 0 && typeof_operand(ancestors) {
        Core as u32
    } else {
        reach
    }
}
/// The units a computed `globalThis` key of unknown value can reach: every
/// language unit, and the platform units the manifest grants and no others.
fn dynamic_global_units(o: &Options) -> u32 {
    let platform = exact_js_vm_api::platform::UNITS;
    let reach = o
        .computed_global_units
        .unwrap_or(511 | RegExpProperties as u32 | o.platform_units);
    reach & !(platform & !o.platform_units)
}
fn property(n: &str, o: &Options) -> u32 {
    match n {
        "match" | "matchAll" | "search" => RegExp as u32,
        "normalize" => Normalize as u32,
        "getBigInt64" | "getBigUint64" | "setBigInt64" | "setBigUint64" => {
            BigInt as u32 | TypedArrays as u32
        }
        // A member named `Intl` can read the global through a proxy or another receiver.
        "Intl" => Intl as u32,
        // A body read as a stream or as bytes, or split in two, whatever
        // the receiver's type: `bodies` settles what it links.
        "body" | "bytes" | "arrayBuffer" | "clone" => (Bodies as u32 & o.platform_units) | READS,
        // A listener is added to an event target, whatever the receiver's type.
        "addEventListener" | "removeEventListener" | "dispatchEvent" => {
            Events as u32 & o.platform_units
        }
        // A signal that aborts after a time is armed by the session's timers.
        "timeout" if o.platform_units & Abort as u32 != 0 => Timers as u32 & o.platform_units,
        // A socket that takes binary frames receives each as an ArrayBuffer.
        "binaryType" if o.platform_units & WebSocket as u32 != 0 => {
            TypedArrays as u32 | (SocketEvents as u32 & o.platform_units)
        }
        "toLocaleString" | "toLocaleDateString" | "toLocaleTimeString" | "toLocaleLowerCase"
        | "toLocaleUpperCase" | "localeCompare"
            if o.declared_locales =>
        {
            Intl as u32
        }
        _ => 0,
    }
}
/// A mark, beside the units, that a body is read in a form of its own.
const READS: u32 = 1 << 31;

/// What a name for a body links. Only a program that names `fetch`,
/// `Response`, `Headers` or `Request` holds a body, so in any other the
/// name links nothing. In one that does, a member named `body`, `bytes`,
/// `arrayBuffer` or `clone` links the unit that reads a body in every form
/// and the streams it reads one through, and an option named `body` whose
/// value is not text as written links that unit alone. A method called by a
/// key the build cannot read counts as each of these members
/// (`response[kind]()`), under the same bound.
fn bodies(mut units: u32, o: &Options) -> u32 {
    let reads = units & READS != 0;
    units &= !READS;
    // A socket that takes binary frames is one only where a socket is named.
    if units & WebSocket as u32 == 0 {
        units &= !(SocketEvents as u32);
    }
    if units & (Fetch as u32 | Request as u32) == 0 {
        units & !(Bodies as u32)
    } else if reads {
        units | (Streams as u32 & o.platform_units)
    } else {
        units
    }
}

/// A value that is text as it is written.
fn textual(value: &Expression) -> bool {
    match value.get_inner_expression() {
        Expression::StringLiteral(_)
        | Expression::TemplateLiteral(_)
        | Expression::NullLiteral(_) => true,
        Expression::CallExpression(call) => match call.callee.get_inner_expression() {
            Expression::Identifier(name) => name.name == "String",
            Expression::StaticMemberExpression(member) => {
                member.property.name == "stringify"
                    && matches!(&member.object, Expression::Identifier(name) if name.name == "JSON")
            }
            _ => false,
        },
        _ => false,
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
fn const_initializer<'a>(
    id: &IdentifierReference<'a>,
    s: &'a Semantic<'a>,
) -> Option<&'a Expression<'a>> {
    let symbol = s
        .scoping()
        .get_reference(id.reference_id.get()?)
        .symbol_id()?;
    if !s.scoping().symbol_flags(symbol).is_const_variable() {
        return None;
    }
    match s.nodes().kind(s.scoping().symbol_declaration(symbol)) {
        AstKind::VariableDeclarator(v) if matches!(v.id, BindingPattern::BindingIdentifier(_)) => {
            v.init.as_ref()
        }
        _ => None,
    }
}
fn literal_key<'a>(x: &'a Expression<'a>, s: &'a Semantic<'a>, depth: u32) -> Option<&'a str> {
    match x.get_inner_expression() {
        Expression::StringLiteral(k) => Some(k.value.as_str()),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
            Some(t.quasis.first()?.value.cooked.as_ref()?.as_str())
        }
        Expression::Identifier(i) if depth < 16 => {
            literal_key(const_initializer(i, s)?, s, depth + 1)
        }
        _ => None,
    }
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
            const_initializer(i, s).is_some_and(|x| known_index_or_symbol(x, s, depth + 1))
        }
        _ => false,
    }
}
fn intl_path(x: &Expression, s: &Semantic, depth: u8) -> Option<String> {
    if depth == 0 {
        return None;
    }
    let x = x.get_inner_expression();
    if global(x, s) == Some("Intl") {
        return Some("Intl".into());
    }
    if let Some(m) = x.as_member_expression() {
        let key = match m {
            MemberExpression::ComputedMemberExpression(m) => literal_key(&m.expression, s, 0),
            _ => m.static_property_name(),
        };
        if global(m.object(), s) == Some("globalThis") {
            return (key == Some("Intl")).then(|| "Intl".into());
        }
        let prefix = intl_path(m.object(), s, depth - 1)?;
        return Some(format!("{prefix}.{}", key.unwrap_or("*")));
    }
    match x {
        Expression::Identifier(i) => intl_path(const_initializer(i, s)?, s, depth - 1),
        Expression::NewExpression(c) => {
            let constructor = intl_path(&c.callee, s, depth - 1)?;
            Some(format!("{constructor}.prototype"))
        }
        _ => None,
    }
}

fn record_intl(
    object: &Expression,
    name: Option<&str>,
    s: &Semantic,
    sites: &mut BTreeSet<String>,
) {
    if let Some(prefix) = intl_path(object, s, 16) {
        sites.insert(format!("{prefix}.{}", name.unwrap_or("*")));
    } else if global(object, s) == Some("globalThis") && name == Some("Intl") {
        sites.insert("Intl".into());
    } else if let Some(
        name @ ("localeCompare" | "toLocaleString" | "toLocaleDateString" | "toLocaleTimeString"
        | "toLocaleLowerCase" | "toLocaleUpperCase" | "formatToParts"
        | "formatRangeToParts"),
    ) = name
    {
        // The member name is a witness even where the receiver's type is dynamic.
        sites.insert(format!("*.{name}"));
    }
}

pub(super) fn check(
    s: &Semantic,
    o: &Options,
    errors: &mut Vec<Diagnostic>,
    mut intl_sites: Option<&mut BTreeSet<String>>,
) -> Analysis {
    let mut units = Core as u32;
    let mut eval_sites = vec![];
    for (id, node) in s.nodes().iter_enumerated() {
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
                let from_global = matches!(
                    s.nodes().ancestor_kinds(id).nth(1),
                    Some(AstKind::VariableDeclarator(v))
                        if v.init.as_ref().and_then(|x| global(x, s)) == Some("globalThis")
                );
                let name = match (&p.key, p.computed) {
                    (key, false) => key.static_name().map(|name| name.to_string()),
                    (key, true) => key
                        .as_expression()
                        .and_then(|x| literal_key(x, s, 0))
                        .map(str::to_owned),
                };
                match name {
                    Some(name) => {
                        units |= property(&name, o);
                        if from_global {
                            units |= unit(&name, o);
                        }
                    }
                    None if from_global => units |= dynamic_global_units(o),
                    None => {}
                }
            }
            // An option named `body` that can be bytes or a stream.
            AstKind::ObjectProperty(p)
                if !p.computed
                    && p.key.static_name().as_deref() == Some("body")
                    && !textual(&p.value) =>
            {
                units |= Bodies as u32 & o.platform_units;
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
            // The key `Intl` can name the global through a reflected or computed read the walk
            // cannot follow (`Reflect.get(globalThis, 'Intl')`), so the literal reaches it.
            AstKind::StringLiteral(l) if l.value == "Intl" => units |= Intl as u32,
            AstKind::IdentifierReference(i) => {
                let Some(reference) = i.reference_id.get() else {
                    continue;
                };
                let r = s.scoping().get_reference(reference);
                if r.symbol_id().is_some() || r.flags().is_type_only() {
                    continue;
                }
                let n = i.name.as_str();
                if n == "Intl" {
                    if let Some(sites) = intl_sites.as_deref_mut() {
                        sites.insert("Intl".into());
                    }
                }
                if n != "BigInt" || !type_dispatched_bigint(span, s.nodes().ancestor_kinds(id)) {
                    units |= read_unit(n, o, s.nodes().ancestor_kinds(id));
                }
                if n == "RegExp" {
                    units |= constructor_properties(span, s.nodes().ancestor_kinds(id));
                }
                if n == "Atomics" {
                    refuse("e6.shared-memory", "Use realm-local storage", span);
                }
            }
            AstKind::StaticMemberExpression(m) => {
                let n = m.property.name.as_str();
                if let Some(sites) = intl_sites.as_deref_mut() {
                    record_intl(&m.object, Some(n), s, sites);
                }
                units |= property(n, o);
                if global(&m.object, s) == Some("Symbol")
                    && matches!(n, "replace" | "split" | "species")
                {
                    units |= RegExp as u32;
                }
                if global(&m.object, s) == Some("globalThis") {
                    units |= read_unit(n, o, s.nodes().ancestor_kinds(id));
                    if n == "RegExp" {
                        units |= constructor_properties(span, s.nodes().ancestor_kinds(id));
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
                let key = literal_key(&m.expression, s, 0);
                if let Some(sites) = intl_sites.as_deref_mut() {
                    record_intl(&m.object, key, s, sites);
                }
                match key {
                    Some(k) => {
                        if restricted(&m.object, k, s) {
                            refuse(
                                "e6.strict-member",
                                "Remove the restricted function property read",
                                span,
                            );
                        }
                        units |= property(k, o);
                        if global(&m.object, s) == Some("Symbol")
                            && matches!(k, "replace" | "split" | "species")
                        {
                            units |= RegExp as u32;
                        }
                        if is_global {
                            units |= read_unit(k, o, s.nodes().ancestor_kinds(id));
                            if k == "RegExp" {
                                units |= constructor_properties(span, s.nodes().ancestor_kinds(id));
                            }
                        }
                    }
                    _ if known_index_or_symbol(&m.expression, s, 0) => {}
                    _ if is_global => units |= dynamic_global_units(o),
                    _ if matches!(s.nodes().ancestor_kinds(id).find(|p|!matches!(p,AstKind::ParenthesizedExpression(_)|AstKind::TSAsExpression(_)|AstKind::TSNonNullExpression(_))),Some(AstKind::CallExpression(c)) if c.callee.get_inner_expression().span()==span) => {
                        units |= RegExp as u32
                            | Normalize as u32
                            | property("localeCompare", o)
                            | property("body", o)
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Analysis {
        required_units: bodies(units, o),
        eval_sites,
    }
}
