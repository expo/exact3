//! Calls to a native module's sources and sends (LLP 1133.002 D13). A call
//! takes keyword arguments only, the interface's options and each
//! platform's words, `apple.desiredAccuracy="threeKilometers"`. After
//! scoping, each call is rewritten into an ordinary data-source call of one
//! record, so the checker, lowering and the seam need nothing new: an option
//! the call writes is `some(value)`, one it omits is `none`, and a platform's
//! words are a record of their own, `none` when the call writes none of them.
//! An omitted word so stays distinct from a written one (D2).
//!
//! A send that answers nothing is called as a statement, as a host command
//! is (LLP 1133.004 D5), its arguments rewritten the same way; an event is
//! bound by `name=action` on the root (`module_events.rs`).

use crate::CompileError;
use contract_syntax::scope::Scope;
use contract_syntax::{Expr, Field, File, ModuleDecl, ModuleKind, ShapeDecl, Span, Stmt, TypeExpr};
use std::collections::{BTreeMap, HashMap};

/// What a call's literals are checked against: the canvases' surface names
/// the file places, and its shapes, by name.
struct Known {
    surfaces: Vec<String>,
    shapes: HashMap<String, ShapeDecl>,
}

/// Rewrite every call of a module name in `file`, and declare the records
/// the calls build. Every refusal in one run.
pub(crate) fn desugar(file: &mut File, scopes: &[Scope]) -> Result<(), Vec<CompileError>> {
    if file.modules.is_empty() {
        return Ok(());
    }
    let modules: HashMap<String, ModuleDecl> = file
        .modules
        .iter()
        .map(|m| (m.name.clone(), m.clone()))
        .collect();
    for m in &file.modules {
        file.shapes.extend(records(m));
    }
    let mut errors = Vec::new();
    declare(file, &modules, &mut errors);
    let surfaces = Known {
        surfaces: surfaces(file),
        shapes: file
            .shapes
            .iter()
            .map(|s| (s.name.clone(), s.clone()))
            .collect(),
    };
    crate::shape_schema::tool_inputs(file, &surfaces.shapes);
    for c in &mut file.components {
        for r in &mut c.resources {
            if let Some(p) = &r.placeholder {
                if modules.contains_key(&p.source) {
                    errors.push(error(
                        "contract-module-placeholder",
                        format!(
                            "`{}` is answered on the device, never at build: write `else empty()`",
                            p.source
                        ),
                        p.span,
                    ));
                }
            }
            let Some(m) = modules.get(&r.source) else {
                continue;
            };
            if m.kind == ModuleKind::Event {
                errors.push(event_kind(m, r.span));
                continue;
            }
            if m.kind == ModuleKind::Send {
                errors.push(error(
                    "contract-module-kind",
                    format!(
                        "`{}` is a send of `{}`: a mutation sends it, `send m = {}(…)`",
                        m.declared, m.package, r.source
                    ),
                    r.span,
                ));
                continue;
            }
            check_answers(m, &r.args, Some(&r.shape), &r.name, r.span, &mut errors);
            if r.identity.is_some() {
                errors.push(error(
                    "contract-module-with",
                    format!("`{}` takes no `with` context", m.declared),
                    r.span,
                ));
            }
            match call(m, std::mem::take(&mut r.args), r.span, &surfaces) {
                Ok(args) => r.args = args,
                Err(e) => errors.extend(e),
            }
        }
        let shapes: HashMap<String, TypeExpr> = c
            .mutations
            .iter()
            .map(|m| (m.name.clone(), m.shape.clone()))
            .collect();
        for a in &mut c.actions {
            stmts(&mut a.body, &modules, &shapes, &surfaces, &mut errors);
        }
    }
    crate::module_events::bind(file, scopes, &mut errors);
    agent_states(file, &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn stmts(
    body: &mut [Stmt],
    modules: &HashMap<String, ModuleDecl>,
    shapes: &HashMap<String, TypeExpr>,
    surfaces: &Known,
    errors: &mut Vec<CompileError>,
) {
    for stmt in body {
        match stmt {
            Stmt::Send {
                target,
                source,
                args,
                span,
            } => {
                let Some(m) = modules.get(source.as_str()) else {
                    continue;
                };
                if m.kind == ModuleKind::Event {
                    errors.push(event_kind(m, *span));
                    continue;
                }
                if m.kind == ModuleKind::Send && m.answers.is_none() {
                    errors.push(error(
                        "contract-module-answers",
                        format!(
                            "`{}` answers nothing: call it as a statement, `{source}(…)`",
                            m.declared
                        ),
                        *span,
                    ));
                    continue;
                }
                if m.kind == ModuleKind::Source {
                    errors.push(error(
                        "contract-module-kind",
                        format!(
                            "`{}` is a source of `{}`: a resource reads it, `resource r = {source}(…) as shape …`",
                            m.declared, m.package
                        ),
                        *span,
                    ));
                    continue;
                }
                if let Some(shape) = shapes.get(target.as_str()) {
                    check_answers(m, args, Some(shape), target, *span, errors);
                }
                match call(m, std::mem::take(args), *span, surfaces) {
                    Ok(rewritten) => *args = rewritten,
                    Err(e) => errors.extend(e),
                }
            }
            Stmt::Command { name, args, span } => {
                let Some(m) = modules.get(name.as_str()) else {
                    continue;
                };
                let refusal = match (m.kind, &m.answers) {
                    (ModuleKind::Send, None) => None,
                    (ModuleKind::Send, Some(_)) => Some(format!(
                        "`{}` answers: a mutation sends it, `send m = {name}(…)`",
                        m.declared
                    )),
                    (ModuleKind::Source, _) => Some(format!(
                        "`{}` is a source of `{}`: a resource reads it, `resource r = {name}(…) as shape …`",
                        m.declared, m.package
                    )),
                    (ModuleKind::Event, _) => {
                        errors.push(event_kind(m, *span));
                        continue;
                    }
                };
                if let Some(message) = refusal {
                    errors.push(error("contract-module-kind", message, *span));
                    continue;
                }
                match call(m, std::mem::take(args), *span, surfaces) {
                    Ok(rewritten) => *args = rewritten,
                    Err(e) => errors.extend(e),
                }
            }
            Stmt::If {
                then, otherwise, ..
            } => {
                stmts(then, modules, shapes, surfaces, errors);
                stmts(otherwise, modules, shapes, surfaces, errors);
            }
            Stmt::Match { some, none, .. } => {
                stmts(&mut some.1, modules, shapes, surfaces, errors);
                stmts(none, modules, shapes, surfaces, errors);
            }
            Stmt::MatchArms { arms, .. } => {
                for arm in arms {
                    stmts(&mut arm.body, modules, shapes, surfaces, errors);
                }
            }
            Stmt::Call { body, .. } => stmts(body, modules, shapes, surfaces, errors),
            Stmt::Let { .. }
            | Stmt::Assign { .. }
            | Stmt::Refresh { .. }
            | Stmt::More { .. }
            | Stmt::Retry { .. } => {}
        }
    }
}

/// The records a call of `m` builds: its options, with a field per
/// platform that has words for it, and each platform's words.
pub(crate) fn records(m: &ModuleDecl) -> Vec<ShapeDecl> {
    if takes_nothing(m) || m.kind == ModuleKind::Event {
        return Vec::new();
    }
    let mut fields = m.options.clone();
    let mut out = Vec::new();
    for w in &m.words {
        let shape = words_record(m, &w.platform);
        fields.push(Field {
            name: w.platform.clone(),
            ty: TypeExpr::Option(Box::new(TypeExpr::Named(shape.clone(), m.span)), m.span),
            span: m.span,
        });
        out.push(ShapeDecl {
            name: shape,
            fields: w
                .words
                .iter()
                .map(|f| Field {
                    ty: TypeExpr::Option(Box::new(f.ty.clone()), f.span),
                    ..f.clone()
                })
                .collect(),
            span: m.span,
        });
    }
    out.push(ShapeDecl {
        name: options_record(m),
        fields,
        span: m.span,
    });
    out
}

fn takes_nothing(m: &ModuleDecl) -> bool {
    m.options.is_empty() && m.words.is_empty()
}

fn options_record(m: &ModuleDecl) -> String {
    format!("{}__options", m.name)
}

fn words_record(m: &ModuleDecl, platform: &str) -> String {
    format!("{}__{platform}", m.name)
}

/// `args`, a call's keyword arguments, as the one record the source takes.
/// `surfaces` are the canvases' surface names the file places.
fn call(
    m: &ModuleDecl,
    args: Vec<Expr>,
    span: Span,
    known: &Known,
) -> Result<Vec<Expr>, Vec<CompileError>> {
    let surfaces = &known.surfaces;
    let mut errors = Vec::new();
    let mut options: Vec<(String, Expr)> = Vec::new();
    let mut words: Vec<(String, Vec<(String, Expr)>)> = Vec::new();
    for arg in args {
        let Expr::NamedArg(name, value, at) = arg else {
            errors.push(error(
                "contract-module-positional",
                format!(
                    "`{}` takes keyword arguments only, `name=value`; its options are {}",
                    m.declared,
                    list(m.options.iter().map(|f| f.name.as_str()))
                ),
                arg.span(),
            ));
            continue;
        };
        let parts: Vec<&str> = name.split('.').collect();
        match parts.as_slice() {
            [option] => {
                if !m.options.iter().any(|f| f.name == *option) {
                    let platform = m.words.iter().any(|w| w.platform == *option);
                    errors.push(error(
                        "contract-module-argument",
                        if platform {
                            format!(
                                "a platform's words are written one by one, `{option}.word=value`"
                            )
                        } else {
                            format!(
                                "`{}` has no option `{option}`; its options are {}",
                                m.declared,
                                list(m.options.iter().map(|f| f.name.as_str()))
                            )
                        },
                        at,
                    ));
                } else if options.iter().any(|(n, _)| n == option) {
                    errors.push(twice(&name, at));
                } else if let Some(e) = m
                    .options
                    .iter()
                    .find(|f| f.name == *option)
                    .and_then(|f| member(&name, &f.ty, &value))
                    .or_else(|| bounded(m, option, &value, surfaces))
                    .or_else(|| literal(m, option, &value))
                    .or_else(|| handler(m, option, &value))
                {
                    errors.push(e);
                } else {
                    options.push((option.to_string(), *value));
                }
            }
            [platform, word] => {
                let Some(w) = m.words.iter().find(|w| w.platform == *platform) else {
                    errors.push(error(
                        "contract-module-argument",
                        format!(
                            "no implementation of `{}` declares words for `{}` on `{platform}`; the platforms with words are {}",
                            m.package,
                            m.declared,
                            list(m.words.iter().map(|w| w.platform.as_str()))
                        ),
                        at,
                    ));
                    continue;
                };
                if !w.words.iter().any(|f| f.name == *word) {
                    errors.push(error(
                        "contract-module-argument",
                        format!(
                            "`{}` declares no word `{word}` for `{}`; its words are {}",
                            w.package,
                            m.declared,
                            list(w.words.iter().map(|f| f.name.as_str()))
                        ),
                        at,
                    ));
                    continue;
                }
                let at_platform = match words.iter_mut().find(|(p, _)| p == platform) {
                    Some((_, given)) => given,
                    None => {
                        words.push((platform.to_string(), Vec::new()));
                        &mut words.last_mut().expect("just pushed").1
                    }
                };
                let declared = w.words.iter().find(|f| f.name == *word).map(|f| &f.ty);
                if at_platform.iter().any(|(n, _)| n == word) {
                    errors.push(twice(&name, at));
                } else if let Some(e) = declared.and_then(|ty| member(&name, ty, &value)) {
                    errors.push(e);
                } else {
                    at_platform.push((word.to_string(), *value));
                }
            }
            _ => errors.push(error(
                "contract-module-argument",
                format!("`{name}` is one option or one platform's word, `platform.word`"),
                at,
            )),
        }
    }
    for f in &m.options {
        let optional = matches!(f.ty, TypeExpr::Option(..));
        if !optional && !options.iter().any(|(n, _)| *n == f.name) {
            errors.push(error(
                "contract-module-argument",
                format!("`{}` needs `{}=…`", m.declared, f.name),
                span,
            ));
        }
    }
    // A shape named by its literal goes as its schema (LLP 1133.016 D15 item 4).
    let sub: serde_json::Value = serde_json::from_str(&m.substitute).unwrap_or_default();
    let paths: Vec<String> = (sub["shapeNames"].as_array().into_iter().flatten())
        .filter_map(|p| p.as_str().map(str::to_owned))
        .collect();
    crate::shape_schema::rewrite(
        &m.declared,
        &paths,
        &mut options,
        &known.shapes,
        &mut errors,
    );
    if !errors.is_empty() {
        return Err(errors);
    }
    if takes_nothing(m) {
        return Ok(Vec::new());
    }
    let take = |given: &mut Vec<(String, Expr)>, f: &Field, wrap: bool| -> Expr {
        match given.iter().position(|(n, _)| *n == f.name) {
            Some(i) => {
                let value = given.remove(i).1;
                if wrap {
                    let at = value.span();
                    Expr::Some(Box::new(value), at)
                } else {
                    value
                }
            }
            None => Expr::None(span),
        }
    };
    let mut fields: Vec<Expr> = m
        .options
        .iter()
        .map(|f| {
            let optional = matches!(f.ty, TypeExpr::Option(..));
            Expr::NamedArg(
                f.name.clone(),
                Box::new(take(&mut options, f, optional)),
                span,
            )
        })
        .collect();
    for w in &m.words {
        let given = words.iter_mut().find(|(p, _)| *p == w.platform);
        let value = match given {
            None => Expr::None(span),
            Some((_, given)) => {
                let record = w
                    .words
                    .iter()
                    .map(|f| Expr::NamedArg(f.name.clone(), Box::new(take(given, f, true)), span))
                    .collect();
                Expr::Some(
                    Box::new(Expr::Call(words_record(m, &w.platform), record, span)),
                    span,
                )
            }
        };
        fields.push(Expr::NamedArg(w.platform.clone(), Box::new(value), span));
    }
    Ok(vec![Expr::Call(options_record(m), fields, span)])
}

/// A literal outside what the declaration admits for `option` (LLP 1133.013
/// D12 items 2 and 3): a number past its `min` or `max` (a poll faster than
/// its floor, a batch past its bound), or a surface no canvas of the file
/// places. A computed one is the runtime's to clamp or refuse.
fn bounded(
    m: &ModuleDecl,
    option: &str,
    value: &Expr,
    surfaces: &[String],
) -> Option<CompileError> {
    let sub: serde_json::Value = serde_json::from_str(&m.substitute).unwrap_or_default();
    if m.request.starts_with("schema:") {
        if let Some((at, rule)) = schema_bound(
            value,
            &sub["schemaWire"][option]["wire"],
            &sub["schemaShapes"],
        ) {
            return Some(error(
                "contract-module-bound",
                format!(
                    "`{}`'s `{option}` requires {rule}; change the literal to meet it",
                    m.declared
                ),
                at,
            ));
        }
    }
    match value {
        Expr::Number(n, at) => {
            let b = &sub["bounds"][option];
            let (min, max) = (b["min"].as_f64(), b["max"].as_f64());
            let out = min.is_some_and(|min| *n < min) || max.is_some_and(|max| *n > max);
            out.then(|| {
                let range = match (min, max) {
                    (Some(min), Some(max)) => format!("from {min} to {max}"),
                    (Some(min), None) => format!("at least {min}"),
                    (None, Some(max)) => format!("at most {max}"),
                    (None, None) => String::new(),
                };
                error(
                    "contract-module-bound",
                    format!("`{}`'s `{option}` is {range}, given {n}", m.declared),
                    *at,
                )
            })
        }
        Expr::Str(text, at)
            if (sub["colorOptions"].as_array().into_iter().flatten()).any(|o| o == option) =>
        {
            exact_kernel_style::Color::parse(text).is_none().then(|| {
                error(
                    "contract-module-color",
                    format!(
                        "`{}`'s `{option}` is a CSS colour, given {text:?}",
                        m.declared
                    ),
                    *at,
                )
            })
        }
        Expr::Str(name, at) => {
            let surface =
                (sub["surfaceOptions"].as_array().into_iter().flatten()).any(|o| o == option);
            (surface && !surfaces.contains(name)).then(|| {
                error(
                    "contract-module-surface",
                    format!(
                        "`{}`'s `{option}` names a canvas's surface; no canvas here places `{name}`, and the file's are {}",
                        m.declared,
                        list(surfaces.iter().map(String::as_str))
                    ),
                    *at,
                )
            })
        }
        _ => None,
    }
}

fn schema_bound(
    value: &Expr,
    wire: &serde_json::Value,
    shapes: &serde_json::Value,
) -> Option<(Span, String)> {
    let kind = wire["kind"].as_str()?;
    let value = match value {
        Expr::Some(inner, _) => inner,
        other => other,
    };
    if kind == "option" {
        return schema_bound(value, &wire["inner"], shapes);
    }
    let rule = match value {
        Expr::Unary(contract_syntax::UnOp::Neg, inner, at) => match inner.as_ref() {
            Expr::Number(n, _) => return schema_bound(&Expr::Number(-n, *at), wire, shapes),
            _ => return None,
        },
        Expr::Number(n, _) => {
            use std::cmp::Ordering::{Greater, Less};
            if kind == "int"
                && (n.fract() != 0.0 || *n < i64::MIN as f64 || *n >= -(i64::MIN as f64))
            {
                return Some((value.span(), "a signed integer".into()));
            }
            let compare = |limit: &serde_json::Value| {
                if kind == "int" {
                    (*n as i64).partial_cmp(&limit.as_i64()?)
                } else {
                    n.partial_cmp(&limit.as_f64()?)
                }
            };
            [("min", Less, "at least"), ("max", Greater, "at most")]
                .into_iter()
                .find_map(|(key, order, words)| {
                    (compare(&wire[key]) == Some(order))
                        .then(|| format!("a number {words} {}", wire[key]))
                })?
        }
        Expr::Str(text, _) => schema_text_bound(text.len(), wire)?,
        Expr::Template(parts, _) => match parts.as_slice() {
            [contract_syntax::TemplatePart::Text(text)] => schema_text_bound(text.len(), wire)?,
            _ => return None,
        },
        Expr::List(items, _) if kind == "list" => {
            if let Some(max) = wire["max_len"]
                .as_u64()
                .filter(|max| items.len() as u64 > *max)
            {
                return Some((value.span(), format!("at most {max} items")));
            }
            return items
                .iter()
                .find_map(|item| schema_bound(item, &wire["item"], shapes));
        }
        Expr::Call(_, args, _) if kind == "named" => {
            let fields = &shapes[wire["name"].as_str()?];
            return args.iter().find_map(|arg| match arg {
                Expr::NamedArg(name, value, _) => {
                    schema_bound(value, &fields[name]["wire"], shapes)
                }
                _ => None,
            });
        }
        _ => return None,
    };
    Some((value.span(), rule))
}

fn schema_text_bound(bytes: usize, wire: &serde_json::Value) -> Option<String> {
    let max = wire["max_bytes"].as_u64()?;
    (bytes as u64 > max).then(|| format!("at most {max} UTF-8 bytes"))
}

/// A computed value where the declaration requires a literal (LLP 1133.026
/// D19 item 4): the Android manifest and the Play Console name each
/// permission a `read` list can ask, so the list is written out. An option
/// that `declares` is a list of records written out (LLP 1133.004 stage 2):
/// the platform registers them at launch, before any post.
fn literal(m: &ModuleDecl, option: &str, value: &Expr) -> Option<CompileError> {
    let sub: serde_json::Value = serde_json::from_str(&m.substitute).unwrap_or_default();
    let required = (sub["literal"].as_array().into_iter().flatten()).any(|o| o == option);
    let declares = sub["declares"][option].is_string();
    if !required || written_out(value).is_some() {
        return None;
    }
    let why = if declares {
        format!(
            "`{}`'s `{option}` is written out, a list of records of literals: the app's declarations are read from it at build",
            m.declared
        )
    } else {
        format!(
            "`{}`'s `{option}` is written out, a list of literals: the permissions it asks are derived from it at bake",
            m.declared
        )
    };
    Some(error("contract-module-literal", why, value.span()))
}

/// A value written out as JSON: a literal, `some` of one or `none`, a
/// record of them (`Shape(field=…)`), or a list of these; `None` for one
/// that computes anything.
fn written_out(value: &Expr) -> Option<serde_json::Value> {
    use serde_json::Value as J;
    Some(match value {
        Expr::Str(s, _) => J::String(s.clone()),
        Expr::Number(n, _) => serde_json::json!(n),
        Expr::Bool(b, _) => J::Bool(*b),
        Expr::None(_) => J::Null,
        Expr::Some(inner, _) => written_out(inner)?,
        Expr::List(items, _) => J::Array(items.iter().map(written_out).collect::<Option<_>>()?),
        Expr::Call(_, args, _) if !args.is_empty() => {
            let mut fields = serde_json::Map::new();
            for arg in args {
                let Expr::NamedArg(name, v, _) = arg else {
                    return None;
                };
                fields.insert(name.clone(), written_out(v)?);
            }
            J::Object(fields)
        }
        _ => return None,
    })
}

/// The app's declarations (LLP 1133.004 stage 2): every value written for
/// an option that `declares`, kept on the name's row as `"declared":
/// {option: [value, …]}`, each value once, in the order first written. A
/// record is named by its `declares` field, and one name means one record
/// across the app: two records of one name that differ are refused, since
/// the platform keeps one definition of each.
fn declare(file: &mut File, modules: &HashMap<String, ModuleDecl>, errors: &mut Vec<CompileError>) {
    let mut found: BTreeMap<String, Vec<(String, serde_json::Value, Span)>> = BTreeMap::new();
    fn walk(
        body: &[Stmt],
        modules: &HashMap<String, ModuleDecl>,
        found: &mut BTreeMap<String, Vec<(String, serde_json::Value, Span)>>,
    ) {
        for stmt in body {
            let (name, args) = match stmt {
                Stmt::Command { name, args, .. } => (name, args),
                Stmt::Send { source, args, .. } => (source, args),
                Stmt::If {
                    then, otherwise, ..
                } => {
                    walk(then, modules, found);
                    walk(otherwise, modules, found);
                    continue;
                }
                Stmt::Match { some, none, .. } => {
                    walk(&some.1, modules, found);
                    walk(none, modules, found);
                    continue;
                }
                Stmt::MatchArms { arms, .. } => {
                    for arm in arms {
                        walk(&arm.body, modules, found);
                    }
                    continue;
                }
                Stmt::Call { body, .. } => {
                    walk(body, modules, found);
                    continue;
                }
                Stmt::Let { .. }
                | Stmt::Assign { .. }
                | Stmt::Refresh { .. }
                | Stmt::More { .. }
                | Stmt::Retry { .. } => continue,
            };
            let Some(m) = modules.get(name.as_str()) else {
                continue;
            };
            let sub: serde_json::Value = serde_json::from_str(&m.substitute).unwrap_or_default();
            let Some(declares) = sub["declares"].as_object() else {
                continue;
            };
            for arg in args {
                let Expr::NamedArg(option, value, at) = arg else {
                    continue;
                };
                if declares.contains_key(option) {
                    if let Some(v) = written_out(value) {
                        found
                            .entry(m.name.clone())
                            .or_default()
                            .push((option.clone(), v, *at));
                    }
                }
            }
        }
    }
    for c in &file.components {
        for a in &c.actions {
            walk(&a.body, modules, &mut found);
        }
    }
    for (name, values) in found {
        let m = &modules[&name];
        let sub: serde_json::Value = serde_json::from_str(&m.substitute).unwrap_or_default();
        let mut declared = serde_json::Map::new();
        let mut defined: HashMap<(String, String), serde_json::Value> = HashMap::new();
        for (option, value, at) in values {
            let key = sub["declares"][&option].as_str().unwrap_or_default();
            if m.package == "@exact/notifications" && option == "actions" {
                let actions = value.as_array().map(Vec::as_slice).unwrap_or_default();
                // UNNotificationCategory supports four actions; banners show the first two.
                // https://developer.apple.com/documentation/usernotifications/unnotificationcategory/actions
                if actions.len() > 4 {
                    errors.push(error(
                        "contract-module-declared",
                        "a notification declares at most four actions".into(),
                        at,
                    ));
                }
                let mut names = std::collections::HashSet::new();
                for action in actions {
                    if let Some(name) = action["action"].as_str() {
                        if name.is_empty() || name.contains([',', '=']) || !names.insert(name) {
                            errors.push(error("contract-module-declared", "notification action names must be nonempty, contain neither `,` nor `=`, and be unique within their list".into(), at));
                        }
                    }
                }
            }
            for record in value.as_array().into_iter().flatten() {
                let Some(id) = record[key].as_str() else {
                    continue;
                };
                match defined.get(&(option.clone(), id.to_owned())) {
                    Some(before) if before != record => errors.push(error(
                        "contract-module-declared",
                        format!(
                            "`{}`'s `{option}` declares `{id}` twice, differently: an {key} means one thing in the app, so write it the same way each time: first {before}, here {record}",
                            m.declared
                        ),
                        at,
                    )),
                    Some(_) => {}
                    None => {
                        defined.insert((option.clone(), id.to_owned()), record.clone());
                    }
                }
            }
            let list = declared
                .entry(option)
                .or_insert_with(|| serde_json::Value::Array(Vec::new()));
            if let Some(list) = list.as_array_mut() {
                if !value.is_null() && !list.contains(&value) {
                    list.push(value);
                }
            }
        }
        for decl in file.modules.iter_mut().filter(|d| d.name == name) {
            let mut sub: serde_json::Value =
                serde_json::from_str(&decl.substitute).unwrap_or_default();
            sub["declared"] = serde_json::Value::Object(declared.clone());
            decl.substitute = sub.to_string();
        }
    }
}

/// A handler named by anything but a string literal (LLP 1133.034 D5): the
/// runner admits the module's call back by the name the call wrote.
fn handler(m: &ModuleDecl, option: &str, value: &Expr) -> Option<CompileError> {
    let sub: serde_json::Value = serde_json::from_str(&m.substitute).unwrap_or_default();
    let named = (sub["handlerOptions"].as_array().into_iter().flatten()).any(|o| o == option);
    (named && !matches!(value, Expr::Str(..))).then(|| {
        error(
            "contract-module-literal",
            format!(
                "`{}`'s `{option}` names a function of the data module's `tools` by a string literal, `{option}=\"placeOrder\"`",
                m.declared
            ),
            value.span(),
        )
    })
}

/// The surface names the canvases of `file` place, `canvas surface=world(…)`.
fn surfaces(file: &File) -> Vec<String> {
    use contract_syntax::Node;
    fn walk(nodes: &[Node], out: &mut Vec<String>) {
        for node in nodes {
            match node {
                Node::Element {
                    tag,
                    attrs,
                    children,
                    ..
                } => {
                    for a in attrs
                        .iter()
                        .filter(|a| tag == "canvas" && a.name == "surface")
                    {
                        if let Expr::Call(name, _, _) = &a.value {
                            out.push(name.clone());
                        }
                    }
                    walk(children, out);
                }
                node => {
                    for list in node.child_lists() {
                        walk(list, out);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    for c in &file.components {
        walk(&c.view, &mut out);
    }
    out
}

/// A string literal outside its argument's vocabulary, refused by the name
/// the call writes rather than the record it becomes.
fn member(name: &str, ty: &TypeExpr, value: &Expr) -> Option<CompileError> {
    let ty = match ty {
        TypeExpr::Option(inner, _) => inner,
        ty => ty,
    };
    let (TypeExpr::Enum(members, _), Expr::Str(given, at)) = (ty, value) else {
        return None;
    };
    (!members.contains(given)).then(|| {
        error(
            "contract-module-argument",
            format!(
                "`{name}` is one of {}, given `{given:?}`",
                list(members.iter().map(String::as_str))
            ),
            *at,
        )
    })
}

/// A resource's or a mutation's `as shape` against what the module answers.
fn check_answers(
    m: &ModuleDecl,
    args: &[Expr],
    shape: Option<&TypeExpr>,
    name: &str,
    span: Span,
    errors: &mut Vec<CompileError>,
) {
    let Some(answers) = typed_answer(m, args).or_else(|| m.answers.clone()) else {
        return;
    };
    if !shape.is_some_and(|shape| same(shape, &answers)) {
        errors.push(error(
            "contract-module-answers",
            format!(
                "`{name}` reads `{}`, which answers `{}`: write `as shape {}`",
                m.declared,
                written(&answers),
                written(&answers)
            ),
            span,
        ));
    }
}

/// What a call of `m` answers when its answer is typed by an argument (LLP
/// 1133.016 D15 item 4): the shape its literal option names.
fn typed_answer(m: &ModuleDecl, args: &[Expr]) -> Option<TypeExpr> {
    let sub: serde_json::Value = serde_json::from_str(&m.substitute).ok()?;
    let by = sub["answersBy"].as_str()?;
    args.iter().find_map(|a| match a {
        Expr::NamedArg(n, v, _) if n == by => match v.as_ref() {
            Expr::Str(shape, at) => Some(TypeExpr::Named(shape.clone(), *at)),
            _ => None,
        },
        _ => None,
    })
}

/// The agent's own top-level state keys, which a module's declared list or
/// value cannot take (LLP 1133.004 §7).
const RESERVED_STATES: &[&str] = &[
    "slots",
    "derives",
    "resources",
    "mutationFailures",
    "mutationRequests",
    "device",
    "writes",
    "failed",
    "pending",
    "streams",
    "watches",
    "faults",
    "background",
    "tasks",
    "queued",
    "sounds",
    "transport",
    "midi",
    "extensions",
    "wakelock",
    "orientationlock",
    "head",
    "focus",
    "language",
    "storage",
    "keyboard",
    "navigation",
    "media",
    "mediaSession",
    "window",
    "canvas",
    "surfaceRefusals",
    "reorder",
    "scrollIntoView",
    "presence",
    "hatches",
    "store",
    "delivery",
    "logic",
    "collections",
    "clock",
    "wake",
    "epoch",
    "incarnation",
    "error",
];

/// Each declared list's and value's state name is one module's, and none of
/// the agent's own keys: two modules' `count`s would read as one.
fn agent_states(file: &File, errors: &mut Vec<CompileError>) {
    let mut owner: HashMap<String, String> = HashMap::new();
    for m in &file.modules {
        let sub: serde_json::Value = serde_json::from_str(&m.substitute).unwrap_or_default();
        for state in [&sub["list"]["state"], &sub["set"]["state"]] {
            let Some(state) = state.as_str() else {
                continue;
            };
            if RESERVED_STATES.contains(&state) {
                errors.push(error(
                    "contract-module-state",
                    format!("`{}` declares the agent's state `{state}`, which is the agent's own: name it another way", m.package),
                    m.span,
                ));
            } else if let Some(other) = owner.get(state).filter(|o| **o != m.package) {
                errors.push(error(
                    "contract-module-state",
                    format!(
                        "`{}` and `{other}` both declare the agent's state `{state}`",
                        m.package
                    ),
                    m.span,
                ));
            } else {
                owner.insert(state.to_owned(), m.package.clone());
            }
        }
    }
}

/// An event named where a call stands.
fn event_kind(m: &ModuleDecl, span: Span) -> CompileError {
    error(
        "contract-module-kind",
        format!(
            "`{}` is an event of `{}`: the root hears it, `{}=action` on the root component's outermost node",
            m.declared, m.package, m.name
        ),
        span,
    )
}

/// Two written types alike, wherever each was written.
pub(crate) fn same(a: &TypeExpr, b: &TypeExpr) -> bool {
    match (a, b) {
        (TypeExpr::Named(a, _), TypeExpr::Named(b, _)) => a == b,
        (TypeExpr::Enum(a, _), TypeExpr::Enum(b, _)) => a == b,
        (TypeExpr::Option(a, _), TypeExpr::Option(b, _))
        | (TypeExpr::List(a, _), TypeExpr::List(b, _)) => same(a, b),
        _ => false,
    }
}

pub(crate) fn written(t: &TypeExpr) -> String {
    match t {
        TypeExpr::Named(n, _) => n.clone(),
        TypeExpr::Enum(members, _) => format!(
            "enum<{}>",
            members
                .iter()
                .map(|m| format!("{m:?}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        TypeExpr::Id(..) => t.to_string(),
        TypeExpr::Option(t, _) => format!("option<{}>", written(t)),
        TypeExpr::List(t, _) => format!("{}[]", written(t)),
        TypeExpr::BoundedList(..) | TypeExpr::Action(..) | TypeExpr::Infer(_) => t.to_string(),
    }
}

fn list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<String> = names.map(|n| format!("`{n}`")).collect();
    if names.is_empty() {
        "none".into()
    } else {
        names.join(", ")
    }
}

fn twice(name: &str, at: Span) -> CompileError {
    error(
        "call-argument-twice",
        format!("`{name}` is given twice"),
        at,
    )
}

pub(crate) fn error(id: &str, message: String, span: Span) -> CompileError {
    CompileError {
        pass: "use",
        id: id.into(),
        message,
        span,
        file: None,
        related: Box::new([]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declare_emits_diagnostics_in_deterministic_module_order() {
        let span = Span::default();
        let module = |name: &str| ModuleDecl {
            name: name.into(),
            declared: name.into(),
            package: format!("@test/{name}"),
            extension: name.into(),
            kind: ModuleKind::Send,
            options: vec![Field {
                name: "items".into(),
                ty: TypeExpr::List(Box::new(TypeExpr::Named("Item".into(), span)), span),
                span,
            }],
            words: Vec::new(),
            answers: None,
            args: Vec::new(),
            raised: String::new(),
            hold: 0,
            budget: 0,
            handler: None,
            live: false,
            request: String::new(),
            sync: None,
            data_only: false,
            imported: false,
            view_only: false,
            substitute: r#"{"literal":["items"],"declares":{"items":"id"}}"#.into(),
            span,
        };
        let call_stmt = |name: &str, label: &str| Stmt::Command {
            name: name.into(),
            args: vec![Expr::NamedArg(
                "items".into(),
                Box::new(Expr::List(
                    vec![Expr::Call(
                        "Item".into(),
                        vec![
                            Expr::NamedArg(
                                "id".into(),
                                Box::new(Expr::Str("same".into(), span)),
                                span,
                            ),
                            Expr::NamedArg(
                                "label".into(),
                                Box::new(Expr::Str(label.into(), span)),
                                span,
                            ),
                        ],
                        span,
                    )],
                    span,
                )),
                span,
            )],
            span,
        };
        for _ in 0..16 {
            let mut file = contract_syntax::parse(
                "component App\n  action run\n    let x = 1\n  view\n    text \"ok\"\n",
            )
            .unwrap();
            file.modules = vec![module("zeta"), module("alpha")];
            file.components[0].actions[0].body = vec![
                call_stmt("zeta", "one"),
                call_stmt("zeta", "two"),
                call_stmt("alpha", "one"),
                call_stmt("alpha", "two"),
            ];
            let errors = desugar(&mut file, &[]).unwrap_err();
            let declared: Vec<&str> = errors
                .iter()
                .filter(|e| e.id == "contract-module-declared")
                .map(|e| e.message.as_str())
                .collect();
            assert_eq!(declared.len(), 2, "{errors:?}");
            assert!(declared[0].starts_with("`alpha`'s"), "{declared:?}");
            assert!(declared[1].starts_with("`zeta`'s"), "{declared:?}");
        }
    }
}
