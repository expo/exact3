//! Source row kinds and their wire forms. Expressions already lower lists and
//! records; decoding adds JSON shape validation and declared-field projection.
use super::{quote, transactional, Checked};
use crate::active::events::replace_once;
use crate::plan::Plan;
use exact_plan::{TypeKind, TypesId};

#[path = "viewport_topology.rs"]
mod topology;
pub(crate) use topology::paint_guard;
#[path = "viewport_rows.rs"]
mod viewport_rows;
use viewport_rows::platform_wire;
pub(crate) use viewport_rows::{platform_row, preserve_viewport_rows};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Form {
    Scalar(&'static str),
    Option,
    List,
    Record,
    Refused(&'static str),
}
pub(crate) const fn form(kind: TypeKind) -> Form {
    match kind {
        TypeKind::Number => Form::Scalar("number"),
        TypeKind::Bool => Form::Scalar("boolean"),
        TypeKind::String => Form::Scalar("string"),
        TypeKind::Option => Form::Option,
        TypeKind::List => Form::List,
        TypeKind::Record => Form::Record,
        TypeKind::Unit => {
            Form::Refused("resource unit needs an authored field and expression representation")
        }
    }
}
/// The richer source family links its validator only where reached. Scalar
/// list pages retain their established wire path and delivered closure.
pub(crate) fn extended(plan: &Plan) -> bool {
    fn rich(plan: &Plan, ty: TypesId) -> bool {
        let t = plan.type_(ty);
        match form(t.kind) {
            Form::Option | Form::Scalar("boolean") => true,
            Form::List => t.elem.is_some_and(|e| rich(plan, e)),
            Form::Record => t
                .fields
                .iter()
                .any(|f| rich(plan, plan.fields[f.0 as usize].ty)),
            _ => false,
        }
    }
    request_helpers(plan)
        || plan.resources.iter().any(|r| {
            rich(plan, r.ty)
                || (transactional(plan)
                    && !crate::routes::enabled(plan)
                    && plan.type_(r.ty).kind == TypeKind::Record)
        })
        || plan.mutations.iter().any(|m| rich(plan, m.ty))
        || plan.fetches.iter().any(|f| !plan.str(f.pointer).is_empty())
}
pub(crate) fn has_record(plan: &Plan) -> bool {
    fn contains(plan: &Plan, ty: TypesId, depth: usize) -> bool {
        if depth > 64 {
            return false;
        }
        let row = plan.type_(ty);
        match form(row.kind) {
            Form::Record => true,
            Form::Option | Form::List => row.elem.is_some_and(|e| contains(plan, e, depth + 1)),
            _ => false,
        }
    }
    plan.resources.iter().any(|r| contains(plan, r.ty, 0))
}
pub(crate) fn decode(plan: &Plan, ty: TypesId, value: &str, path: Option<&str>) -> Checked<String> {
    fn at(
        plan: &Plan,
        ty: TypesId,
        value: &str,
        path: Option<&str>,
        depth: usize,
        strict: bool,
    ) -> Checked<String> {
        if depth > 64 {
            return Err("a shape nests deeper than 64".into());
        }
        let row = plan.type_(ty);
        let child = |ty, v: &str, path: Option<&str>| at(plan, ty, v, path, depth + 1, strict);
        Ok(match form(row.kind) {
            Form::Scalar("string") if !row.fields.is_empty() => {
                let words = row
                    .fields
                    .iter()
                    .map(|id| quote(plan.str(plan.field(id).name)))
                    .collect::<Vec<_>>()
                    .join(",");
                format!("(v=>{{if(![{words}].includes(v))throw Error('expected an enum member');return v}})({value})")
            }
            Form::Scalar(t) => format!(
                "{}({value},'{}')",
                if strict { "$scalar" } else { "scalar" },
                t
            ),
            Form::Option => {
                let elem = row.elem.ok_or("option element")?;
                if plan.type_(elem).kind == TypeKind::Option {
                    return Err("resource nested option needs a tagged representation".into());
                }
                format!("({value}==null?null:{})", child(elem, value, path)?)
            }
            Form::List => {
                let array = if strict { "$array" } else { "array" };
                let list = crate::list_maximum::limit(plan, ty, &format!("{array}({value})"), path);
                let items = path.map(|path| format!("{path}[]"));
                format!(
                    "{list}.map(v=>{})",
                    child(row.elem.ok_or("list element")?, "v", items.as_deref())?
                )
            }
            Form::Record => {
                let structured =
                    transactional(plan) || plan.facts.development || crate::routes::enabled(plan);
                if !strict && row.fields.is_empty() {
                    return Ok(if structured {
                        format!("(v=>{{if(!v||typeof v!=='object'||Array.isArray(v))throw Error('expected an object, got '+(Array.isArray(v)?'an array':v===null?'null':typeof v));return []}})({value})")
                    } else {
                        format!("record({value},[])")
                    });
                }
                let fields = row
                    .fields
                    .iter()
                    .map(|id| {
                        let f = &plan.fields[id.0 as usize];
                        let field = path.map(|path| format!("{path}.{}", plan.str(f.name)));
                        let name = quote(plan.str(f.name));
                        if strict {
                            Ok(format!(
                                "[{},v=>{},{}]",
                                name,
                                child(f.ty, "v", field.as_deref())?,
                                plan.type_(f.ty).kind == TypeKind::Option
                            ))
                        } else if structured {
                            Ok(format!(
                                "field({value},{name},v=>{})",
                                child(f.ty, "v", field.as_deref())?
                            ))
                        } else {
                            Ok(format!(
                                "[{name},v=>{}]",
                                child(f.ty, "v", field.as_deref())?
                            ))
                        }
                    })
                    .collect::<Checked<Vec<_>>>()?
                    .join(",");
                if strict {
                    format!("$record({value},[{fields}])")
                } else if structured {
                    format!("[{fields}]")
                } else {
                    format!("record({value},[{fields}])")
                }
            }
            Form::Refused(why) => return Err(why.into()),
        })
    }
    at(
        plan,
        ty,
        value,
        (!plan.list_maxima.is_empty()).then_some(path).flatten(),
        0,
        extended(plan),
    )
}
pub(crate) fn selected(plan: &Plan, pointer: exact_plan::StrId, value: &str) -> String {
    let pointer = plan.str(pointer);
    if pointer.is_empty() {
        value.into()
    } else {
        format!("$pointer({value},{})", quote(pointer))
    }
}
const HELPERS: &str = "function $kind(v){return v===null?'null':Array.isArray(v)?'an array':({boolean:'a bool',number:'a number',string:'a string',object:'an object'})[typeof v]}function $scalar(v,t){if(typeof v!==t)throw Error('expected '+({boolean:'a bool',number:'a number',string:'a string'})[t]+', got '+$kind(v));if(t==='number'&&!Number.isFinite(v))throw Error('a number out of range');return v}function $array(v){if(!Array.isArray(v))throw Error('expected an array, got '+$kind(v));return v}function $record(v,fields){if(!v||typeof v!=='object'||Array.isArray(v))throw Error('expected an object, got '+$kind(v));return fields.map(([n,f,o])=>{if(!Object.hasOwn(v,n)){if(o)return null;throw Error('field `'+n+'` is missing')}try{return f(v[n])}catch(e){throw Error('field `'+n+'`: '+e.message)}})}function $pointer(v,p){for(const t of p.slice(1).split('/')){const k=t.replaceAll('~1','/').replaceAll('~0','~');if(v===null||typeof v!=='object'||!Object.hasOwn(v,k)||(Array.isArray(v)&&! /^(0|[1-9][0-9]*)$/.test(k)))throw Error('the reply has nothing at `'+p+'`');v=v[k]}return v}";

pub(crate) fn helpers(plan: &Plan) -> String {
    let requests = if request_helpers(plan) {
        REQUEST_HELPERS
    } else {
        ""
    };
    let decode = if plan.fetches.iter().any(|f| !plan.str(f.pointer).is_empty()) {
        HELPERS
    } else {
        HELPERS.split_once("function $pointer").unwrap().0
    };
    format!("{decode}{requests}")
}

const APPLY_FAILURE: &str =
    "function failedTurn(apply){apply({failure:['error',turn.error.message,'']})();";
const MARK_FAILURE: &str = "function failedTurn(entry,error){const row=entry.mutation===undefined?resources[entry.resource]:mutations[entry.mutation];if(entry.mutation===undefined){row.active=null;row.failed=true}else row.active=row.active.filter(e=>e!==entry);row.pending=!!row.active?.length;row.failure=['error',error.message,''];";

/// Hooks must still name the runtime they extend; a missing hook refuses the build.
fn spent(
    plan: &Plan,
    mut runtime: String,
    reuse: bool,
    instances: &crate::routes::InstanceSlots<'_>,
    late: bool,
) -> Checked<String> {
    let recovery = plan.facts.covered_regions.get() && !plan.fetches.is_empty();
    let clock = if crate::admission::clock::enabled(plan) && reuse {
        "/*clock.release*/"
    } else {
        ""
    };
    let release = if !recovery {
        format!("scan(true);schedule();{clock}release();verdict='Accepted';")
    } else if reuse {
        format!("if(!retry){{scan(true);schedule();{clock}}}release();verdict='Accepted';")
    } else {
        format!("if(!retry){{scan(true);schedule();{clock}release();}}verdict='Accepted';")
    };
    if recovery {
        runtime = replace_once(
            &runtime,
            "function turn(body){",
            "function turn(body,retry){",
        )?;
    }
    let normal_release = format!("{clock}release();scan(true);verdict='Accepted';");
    for (from, to) in [
        (normal_release.as_str(), release.as_str()),
        (
            "forced.clear();scan(false);verdict=",
            if plan
                .mutations
                .iter()
                .any(|m| m.mode == exact_plan::MutationMode::Queue && m.then.is_some())
            {
                "forced.clear();scan(false);schedule();verdict="
            } else {
                "forced.clear();verdict="
            },
        ),
        ("}schedule();return verdict;", "}return verdict;"),
        (
            "turn(apply({failure:['error',turn.error.message,'']}))",
            if reuse {
                "failedTurn(apply)"
            } else {
                "failedTurn(entry,turn.error)"
            },
        ),
    ] {
        runtime = replace_once(&runtime, from, to)?;
    }
    // The failed mark is the starting state for the recovery turn.
    runtime.push_str(if reuse { APPLY_FAILURE } else { MARK_FAILURE });
    let viewport = !recovery && !plan.fetches.is_empty() && crate::viewport_list::enabled(plan);
    if viewport {
        runtime.push_str("viewportBegin();try{");
    }
    if recovery {
        runtime.push_str(if reuse {
            "return turn(()=>{},true)"
        } else {
            "turn(()=>{},true);return verdict='CommitRefused'"
        });
    } else if plan.fetches.is_empty() {
        runtime.push_str(if reuse {
            "sync();try{gates();prepared=view();commitView();release()}catch(cause){console.error(cause)}return verdict='Accepted'"
        } else {
            "try{prepared=view();commitView()}catch(cause){console.error(cause)}return verdict='CommitRefused'"
        });
    } else if reuse || instances.ordinary || instances.keeps() || late {
        let sync = if reuse && !plan.mutations.is_empty() {
            "sync();"
        } else {
            ""
        };
        // Keyed gates speculatively gather refreshed families after the spent
        // mutation has settled.
        let (before, after) = if keyed(plan) { (sync, "") } else { ("", sync) };
        let clears_refresh = reuse && plan.mutations.iter().any(|m| !m.refreshes.is_empty());
        let (gates, release, verdict) = if reuse {
            ("gates();", ";release()", "saved?'CommitRefused':'Accepted'")
        } else {
            ("", "", "'CommitRefused'")
        };
        let (frame, finish) = if instances.keeps() {
            (
                ",frame=keptTurn",
                "else if(keptTurn===frame)keptFinish(frame)",
            )
        } else {
            ("", "")
        };
        let restore = match clears_refresh {
            true => "{putBack(saved);forced.clear()}",
            false if instances.keeps() => "{putBack(saved)}",
            false => "putBack(saved)",
        };
        runtime.push_str(&format!(
            "{before}let saved=snapshot(){frame};{after}try{{{gates}prepared=view();saved=0;commitView(){release}}}catch(e){{console.error(e);if(saved){restore}{finish}}}return verdict={verdict}"
        ));
    } else {
        // This path prepares only the view. Its speculative writes are to the view caches.
        let (before, accepted, refused) = if plan.facts.binding_graph.get() {
            ("let p=1;", "p=0;", ";if(p)cacheRefuse()")
        } else {
            ("", "", "")
        };
        runtime.push_str(&format!(
            "{before}try{{prepared=view();{accepted}commitView()}}catch(e){{console.error(e){refused}}}return verdict='CommitRefused'"
        ));
    }
    if viewport {
        runtime.push_str("}finally{viewportEnd()}");
    }
    runtime.push('}');
    Ok(runtime)
}

pub(crate) const GATES_END: &str = "/*resource.gates.end*/";

fn replace_section(runtime: &mut String, from: &str, to: &str, body: &str) -> Checked<()> {
    let once = |hook: &str| {
        let mut found = runtime.match_indices(hook);
        match (found.next(), found.next()) {
            (Some((at, _)), None) => Ok(at),
            _ => Err(format!("source hook must match exactly once: {hook}")),
        }
    };
    let (start, end) = (once(from)?, once(to)?);
    if start >= end {
        return Err(format!("expected {from} before {to}"));
    }
    runtime.replace_range(start..end, body);
    Ok(())
}

pub(crate) fn wire(
    plan: &Plan,
    mut runtime: String,
    instances: &crate::routes::InstanceSlots<'_>,
    late: bool,
    development: bool,
) -> Checked<String> {
    if keyed(plan) {
        let head = "function gates(){";
        if plan.mutations.is_empty() {
            // A resource owns at most one pending request. Check its slot directly.
            replace_section(&mut runtime, "function send(", head, "")?;
            runtime = replace_once(
                &runtime,
                "const wanted=[...resources.map(r=>r.active).filter(Boolean),...mutations.flatMap(m=>m.active).sort((a,b)=>a.number-b.number)];",
                "const wanted=resources.map(r=>r.active).filter(Boolean);",
            )?;
            runtime = replace_once(
                &runtime,
                "!wanted.includes(entry)",
                "resources[entry.resource]?.active!==entry",
            )?;
        }
        let gates = include_str!("sources-keyed.js");
        let app_families = plan
            .resources
            .iter()
            .any(|r| !r.each.is_empty() && crate::app_data::esm::resource(plan, &r));
        if app_families {
            let request =
                "row.active=enabled?{resource:index,request:f.request(args),forced:force}:null;";
            let launch = "row.seq=++$appSeq;if(enabled)$appPending.push([index,row.seq,f.source,args,null]);";
            let gates = replace_once(
                gates,
                request,
                &format!("if(f.appMember){{{launch}}}else{{{request}}}"),
            )?;
            replace_section(&mut runtime, head, GATES_END, &gates)?;
        } else {
            replace_section(&mut runtime, head, GATES_END, gates)?;
        }
    }
    runtime = replace_once(&runtime, GATES_END, "")?;
    runtime = platform_wire(plan, runtime)?;
    runtime = crate::mutation::guard_gates(plan, runtime, keyed(plan))?;
    let operations = graphql(plan).map(quote).collect::<Vec<_>>();
    if !operations.is_empty() {
        // A GraphQL service reports a failed operation in the reply's `errors`, often with
        // status 200 (GraphQL specification, "Response Format"); the first error is the
        // failure, as the runner reads it.
        let decode = "try{return {value:row.decode(";
        let envelope = format!(
            "if([{}].includes(source)&&Array.isArray(parsed?.errors)&&parsed.errors.length){{const first=parsed.errors[0],code=first?.extensions?.code;return {{failure:['error',source+': '+(typeof first?.message==='string'?first.message:'the GraphQL operation failed'),typeof code==='string'?code:'']}};}}",
            operations.join(",")
        );
        runtime = replace_once(&runtime, decode, &format!("{envelope}{decode}"))?;
    }
    if development {
        runtime = wire_unhandled_failure_log(plan, runtime)?;
    }
    if !extended(plan) {
        return spent(plan, runtime, true, instances, late);
    }
    let reuse = request_helpers(plan) || keyed(plan);
    runtime = spent(plan, runtime, reuse, instances, late)?;
    replace_section(&mut runtime, "function scalar(", "function snapshot(", "")?;
    if plan.fetches.iter().any(|f| !plan.str(f.pointer).is_empty()) {
        let pointers = plan
            .fetches
            .iter()
            .map(|f| quote(plan.str(f.pointer)))
            .collect::<Vec<_>>()
            .join(",");
        runtime = format!("const sourcePointers=[{pointers}];{runtime}");
        let from = "row.decode(parsed)";
        runtime=replace_once(&runtime,from,"row.decode(entry.mutation===undefined||!sourcePointers[entry.source]?parsed:$pointer(parsed,sourcePointers[entry.source]))")?;
    }
    Ok(runtime)
}

/// Resource indices whose `failed(res)` or `failure(res)` is never read by any bytecode body in `plan`.
fn unobserved_failure_resources(plan: &Plan) -> Vec<usize> {
    use exact_plan::{Opcode, Operand};
    let mut observed = std::collections::BTreeSet::new();
    plan.each_code(&mut |body| {
        let slice = &plan.code[body.offset as usize..(body.offset + body.len) as usize];
        for ins in exact_plan::bytecode::instructions(slice).flatten() {
            if matches!(ins.op, Opcode::FailedResource | Opcode::FailureResource) {
                for (operand, arg) in ins.op.operands().iter().zip(ins.args) {
                    if *operand == Operand::Idx("resources") {
                        observed.insert(arg as usize);
                    }
                }
            }
        }
    });
    (0..plan.resources.len())
        .filter(|&i| {
            !observed.contains(&i)
                && !platform(plan, &plan.resources[i])
                && !crate::world::resource(plan, &plan.resources[i])
                && !crate::app_data::esm::resource(plan, &plan.resources[i])
        })
        .collect()
}

/// In development builds, log unhandled resource failures (decode/shape/HTTP/network) to
/// `console.error` so `else empty()` never hides schema mismatches silently (`P9`: 0 B in release).
fn wire_unhandled_failure_log(plan: &Plan, runtime: String) -> Checked<String> {
    let silent = unobserved_failure_resources(plan);
    if silent.is_empty() {
        return Ok(runtime);
    }
    let anchor = "row.failed=!success;row.failure=answer.failure||null;";
    if runtime.matches(anchor).count() != 1 {
        return Ok(runtime);
    }
    let indices = silent
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let id_expr = if keyed(plan) {
        "row.family??entry.resource"
    } else {
        "entry.resource"
    };
    let log = format!(
        "{anchor}if(!success&&[{indices}].includes({id_expr}))console.error('exact: unhandled resource failure ['+answer.failure[0]+'] '+answer.failure[1]);"
    );
    Ok(runtime.replacen(anchor, &log, 1))
}

#[cfg(test)]
mod tests {
    #[test]
    fn seeded_keyed_resource_hooks_require_exactly_one_anchor() {
        let plan = contract::compile(include_str!(
            "../../apps/web-fixture/src3-items/app.contract"
        ))
        .unwrap();
        let plan = crate::plan::Plan::new(&plan);
        let runtime = crate::mutation::full_transaction();
        let wire = |runtime| super::wire(&plan, runtime, &Default::default(), false, false);
        assert!(wire(runtime.clone()).is_ok());
        for anchor in ["function gates(){", super::GATES_END] {
            for replacement in [String::new(), anchor.repeat(2)] {
                assert!(wire(runtime.replace(anchor, &replacement)).is_err());
            }
        }
    }
    #[test]
    fn seeded_source_runtime_hooks_refuse_missing_text() {
        let plan =
            contract::compile(include_str!("../../apps/web-fixture/sources/app.contract")).unwrap();
        let plan = crate::plan::Plan::new(&plan);
        let runtime = crate::mutation::full_transaction();
        let wire = |runtime| super::wire(&plan, runtime, &Default::default(), false, false);
        assert!(wire(runtime.clone()).is_ok());
        for hook in [
            "release();scan(true);verdict='Accepted';",
            "forced.clear();scan(false);verdict=",
            "}schedule();return verdict;",
            "turn(apply({failure:['error',turn.error.message,'']}))",
            "function scalar(",
            "function snapshot(",
        ] {
            assert!(runtime.contains(hook));
            assert!(wire(runtime.replace(hook, "missing")).is_err(), "{hook}");
        }
    }
}

/// Every request carrier has one admission row. Secrets require a session store.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Carrier {
    Method,
    ConstantHeader,
    ArgumentHeader,
    SecretHeader,
    EmptyBody,
    JsonBody,
    GraphqlBody,
    Pointer,
}
pub(crate) fn carrier(row: Carrier) -> Result<(), &'static str> {
    match row {
        Carrier::Method
        | Carrier::ConstantHeader
        | Carrier::ArgumentHeader
        | Carrier::EmptyBody
        | Carrier::JsonBody
        | Carrier::GraphqlBody
        | Carrier::Pointer => Ok(()),
        Carrier::SecretHeader => Err(
            "source secret header needs a session secret store; use a public header or a server endpoint",
        ),
    }
}
/// Sources that post a GraphQL operation, by name.
pub(crate) fn graphql<'a>(plan: &'a Plan<'_>) -> impl Iterator<Item = &'a str> + 'a {
    plan.fetches
        .iter()
        .filter(|f| plan.str(f.body) == "graphql")
        .map(|f| plan.str(plan.sources[f.source.0 as usize].name))
}
/// Established scalar string/bool requests keep their delivered closure.
pub(crate) fn carried(plan: &Plan, f: &exact_plan::FetchesRow) -> bool {
    let params: Vec<_> = plan.fetch_parts(f.params).map(|(n, _)| n).collect();
    !f.headers.is_empty()
        || !plan.str(f.pointer).is_empty()
        || !matches!(plan.str(f.body), "" | "json")
        || (!plan.str(f.body).is_empty()
            && (params.windows(2).any(|w| w[0] > w[1])
                || plan.sources[f.source.0 as usize].params.iter().any(|p| {
                    !matches!(
                        plan.type_(plan.source_params[p.0 as usize].ty).kind,
                        TypeKind::String | TypeKind::Bool
                    )
                })))
}
fn request_helpers(plan: &Plan) -> bool {
    plan.fetches
        .iter()
        .any(|f| carried(plan, f) || (!transactional(plan) && !plan.str(f.body).is_empty()))
}
fn template(text: &str, names: &[&str], url: bool) -> Checked<String> {
    let mut rest = text;
    let mut parts = vec![];
    while let Some(at) = rest.find('{') {
        parts.push(quote(&rest[..at]));
        let end = rest[at..]
            .find('}')
            .ok_or("source template closing brace")?
            + at;
        let name = &rest[at + 1..end];
        if name.starts_with("secret:") {
            carrier(Carrier::SecretHeader)?;
        }
        let i = names
            .iter()
            .position(|n| *n == name)
            .ok_or("source template parameter")?;
        parts.push(format!(
            "{}(args[{i}])",
            if url { "$encode" } else { "String" }
        ));
        rest = &rest[end + 1..];
    }
    parts.push(quote(rest));
    Ok(parts.join("+"))
}
fn member(name: &str) -> String {
    quote(&(serde_json::to_string(name).unwrap() + ":"))
}

/// JSON text, rather than an intermediate object: sorted keys also stay sorted
/// for integer-looking names. Numbers use the runner's JavaScript spelling.
fn encode(plan: &Plan, ty: TypesId, v: &str, depth: usize) -> Checked<String> {
    if depth > 64 {
        return Err("source argument shape nests deeper than 64".into());
    }
    let row = plan.type_(ty);
    Ok(match form(row.kind) {
        Form::Scalar("number") => format!("$jsonNumber({v})"),
        Form::Scalar("string") => format!("JSON.stringify({v})"),
        Form::Scalar(_) => format!("String({v})"),
        Form::Option => {
            let elem = row.elem.ok_or("option element")?;
            if plan.type_(elem).kind == TypeKind::Option {
                return Err("source nested option needs a tagged representation".into());
            }
            format!("({v}==null?'null':{})", encode(plan, elem, v, depth + 1)?)
        }
        Form::List => format!(
            "'['+{v}.map(v=>{}).join(',')+']'",
            encode(plan, row.elem.ok_or("list element")?, "v", depth + 1)?
        ),
        Form::Record => {
            let mut fields: Vec<_> = row
                .fields
                .iter()
                .enumerate()
                .map(|(i, id)| {
                    (
                        plan.str(plan.fields[id.0 as usize].name),
                        i,
                        plan.fields[id.0 as usize].ty,
                    )
                })
                .collect();
            fields.sort_by_key(|(n, ..)| *n);
            let fields = fields
                .into_iter()
                .map(|(n, i, t)| {
                    Ok(format!(
                        "{}+{}",
                        member(n),
                        encode(plan, t, &format!("{v}[{i}]"), depth + 1)?
                    ))
                })
                .collect::<Checked<Vec<_>>>()?;
            format!(
                "'{{'+{}+'}}'",
                if fields.is_empty() {
                    "''".into()
                } else {
                    fields.join("+','+")
                }
            )
        }
        Form::Refused(why) => return Err(why.into()),
    })
}
pub(crate) const REQUEST_HELPERS: &str = "const $encode=v=>encodeURIComponent(String(v)).replace(/[!'()*]/g,c=>'%'+c.charCodeAt(0).toString(16).toUpperCase());function $jsonNumber(n){if(!Number.isFinite(n))throw Error('source argument is not finite');return String(n)}function $headers(h){for(const [n,v]of h)if(/[\\r\\n\\0]/.test(v))throw Error('the header `'+n+'` would have a line break');return h}";

pub(crate) fn request(plan: &Plan, f: &exact_plan::FetchesRow) -> Checked<String> {
    let exact_plan::FetchesRow {
        source,
        method,
        url,
        origin: _,
        params,
        headers,
        body,
        document,
        pointer,
    } = *f;
    carrier(Carrier::Method)?;
    carrier(Carrier::Pointer)?;
    let names: Vec<_> = plan.fetch_parts(params).map(|(n, _)| n).collect();
    let body_kind = match plan.str(body) {
        "" => Carrier::EmptyBody,
        "json" => Carrier::JsonBody,
        "graphql" => Carrier::GraphqlBody,
        _ => return Err("source body kind is unknown; use json".into()),
    };
    carrier(body_kind)?;
    let _ = pointer;
    let mut hs = vec![];
    for (n, v) in plan.fetch_parts(headers) {
        carrier(if v.contains("{secret:") {
            Carrier::SecretHeader
        } else if v.contains('{') {
            Carrier::ArgumentHeader
        } else {
            Carrier::ConstantHeader
        })?;
        hs.push((n.to_string(), template(v, &names, false)?));
    }
    if !hs.iter().any(|(n, _)| n.eq_ignore_ascii_case("accept")) {
        hs.push(("Accept".into(), quote("application/json")));
    }
    if !plan.str(body).is_empty()
        && !hs
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case("content-type"))
    {
        hs.push(("Content-Type".into(), quote("application/json")));
    }
    let headers = hs
        .into_iter()
        .map(|(n, v)| format!("[{},{}]", quote(&n), v))
        .collect::<Vec<_>>()
        .join(",");
    let signature = &plan.sources[source.0 as usize];
    let mut fields = names
        .iter()
        .enumerate()
        .map(|(i, n)| (*n, i))
        .collect::<Vec<_>>();
    fields.sort_by_key(|(n, _)| *n);
    let body = if plan.str(body).is_empty() {
        "''".into()
    } else {
        let fields = fields
            .into_iter()
            .map(|(n, i)| {
                Ok(format!(
                    "{}+{}",
                    member(n),
                    encode(
                        plan,
                        plan.source_params[signature.params.start as usize + i].ty,
                        &format!("args[{i}]"),
                        0
                    )?
                ))
            })
            .collect::<Checked<Vec<_>>>()?;
        format!(
            "'{{'+{}+'}}'",
            if fields.is_empty() {
                "''".into()
            } else {
                fields.join("+','+")
            }
        )
    };
    let body = if matches!(body_kind, Carrier::GraphqlBody) {
        let document = serde_json::to_string(plan.str(document)).unwrap();
        let head = quote(&format!(r#"{{"query":{document},"variables":"#));
        format!("{head}+{body}+'}}'")
    } else {
        body
    };
    Ok(format!(
        "args=>({{method:{},url:{},body:{body},headers:$headers([{headers}])}})",
        quote(plan.str(method)),
        template(plan.str(url), &names, true)?
    ))
}

pub(crate) fn constant(plan: &Plan, slot: &exact_plan::SlotsRow) -> bool {
    use exact_plan::Opcode::*;
    exact_plan::bytecode::instructions(plan.code(slot.init)).all(|i| {
        i.is_ok_and(|i| {
            matches!(
                i.op,
                Bool | Number
                    | Str
                    | None
                    | Some
                    | List
                    | Record
                    | Unit
                    | Return
                    | BindLocal
                    | LoadLocal
                    | DropLocal
                    | Field
            )
        })
    })
}
pub(crate) fn delayed(plan: &Plan, slot: &exact_plan::SlotsRow) -> bool {
    (slot.owner.is_some() || slot.late) && !constant(plan, slot)
}
pub(crate) fn state(plan: &Plan, slot: &exact_plan::SlotsRow) -> Checked<()> {
    use exact_plan::Opcode::*;
    if slot.persist && slot.owner.is_some() {
        return Err(crate::list_maximum::without_carrier(
            plan,
            slot.ty,
            plan.str(slot.name),
            "source persisted state needs a session persistence carrier; remove persist",
        ));
    }
    let index = plan
        .slots
        .iter()
        .position(|s| s.name == slot.name)
        .ok_or("initializer slot is absent")?;
    for instruction in exact_plan::bytecode::instructions(plan.code(slot.init)) {
        let i = instruction.map_err(|e| format!("source state initializer instruction: {e:?}"))?;
        let allowed = match i.op {
            LoadSlot => {
                ((slot.late || slot.owner.is_some())
                    && plan.slots[i.args[0] as usize].owner.is_none()
                    && !plan.slots[i.args[0] as usize].late)
                    || i.args[0] < index as u64
                    || plan.router.is_some_and(|r| r.0 as u64 == i.args[0])
            }
            LoadResource => slot.owner.is_some() || slot.late,
            LoadItem | LoadBound | LoadIndex => slot.owner.is_some(),
            StoreSlot | Refresh | Send | Command | NativeProps | PendingMutation
            | FailedMutation | FailureMutation => false,
            Call => exact_plan::Stdlib::from_wire(i.args[0] as u8).is_some_and(|f| {
                matches!(
                    crate::expr::function(f),
                    crate::expr::Disposition::Lowered(_) | crate::expr::Disposition::Elsewhere(_)
                )
            }),
            op => matches!(
                crate::expr::opcode(op),
                crate::expr::Disposition::Lowered(_)
            ),
        };
        if !allowed {
            let read = match i.op {
                LoadSlot => format!(
                    "reads state `{}`",
                    plan.str(plan.slots[i.args[0] as usize].name)
                ),
                LoadResource => format!(
                    "reads source `{}`",
                    plan.str(plan.resources[i.args[0] as usize].source)
                ),
                op => format!("uses {op:?}"),
            };
            return Err(format!("source state initializer `{}` {read} before its input is available; read earlier state, route inputs, or a resource in an activated component", plan.str(slot.name)));
        }
    }
    Ok(())
}
pub(crate) fn initial(plan: &Plan, id: u32, census: &mut crate::census::Census) -> String {
    let slot = &plan.slots[id as usize];
    let site = format!("slot:{id}");
    match state(plan, slot) {
        Err(why) => {
            census.refuse(site, why);
            "null".into()
        }
        Ok(()) if delayed(plan, slot) => "null".into(),
        Ok(()) => crate::list_maximum::admit(
            plan,
            slot.ty,
            census.expression(plan, slot.init, &crate::expr::Scope::default(), &site),
            plan.str(slot.name),
        ),
    }
}
pub(crate) fn root_initializers(plan: &Plan, census: &mut crate::census::Census) -> Option<String> {
    let body = crate::resource::slots(plan)
        .iter()
        .enumerate()
        .filter_map(|(i, id)| {
            let slot = &plan.slots[*id as usize];
            (slot.owner.is_none() && delayed(plan, slot)).then(|| {
                let value = census.expression(
                    plan,
                    slot.init,
                    &crate::expr::Scope::default(),
                    &format!("slot:{id}"),
                );
                let value = crate::list_maximum::admit(plan, slot.ty, value, plan.str(slot.name));
                format!("s{i}={value};")
            })
        })
        .collect::<String>();
    (!body.is_empty()).then(|| {
        format!("let initialized=false;function initialize(){{if(!initialized){{{body}initialized=true;}}}}")
    })
}

#[cfg(test)]
mod request_tests {
    include!("../tests/sources-carriers/mod.rs");
}

/// Outside a route's existing input mechanism, changing request arguments
/// still needs an input identity; immutable state is a constant argument here.
pub(crate) fn arguments(plan: &Plan, row: &exact_plan::ResourcesRow) -> Checked<String> {
    if !crate::routes::enabled(plan) && !keyed(plan) {
        let written = crate::active::writable(plan);
        for arg in row.args.iter() {
            if crate::active::access(plan, plan.arg(arg).expr, exact_plan::Opcode::LoadSlot)
                .iter()
                .any(|s| written.contains(s))
            {
                return Err("resource changing arguments need request input identity; use a constant argument or a routed resource".into());
            }
        }
    }
    row.args
        .iter()
        .map(|a| crate::expr::expr(plan, plan.arg(a).expr))
        .collect::<Checked<Vec<_>>>()
        .map(|v| v.join(","))
}

/// Admission is independent for each resource feature; the row type and a
/// constant placeholder already have the source table's representation.
pub(crate) fn resource(plan: &Plan, row: &exact_plan::ResourcesRow) -> Checked<String> {
    for (unsupported, why) in [
        (
            row.placeholder.is_some(),
            "resource placeholder source needs synchronous placeholder delivery; use a constant else empty value",
        ),
        (
            row.reader,
            "resource reader needs streaming delivery; use a one-shot source",
        ),
        // A declared source's `keep` is a native host's kept image (LLP 1162.000 D2): a
        // page's boot neither seeds nor forgets it, so the web lowers it as nothing.
        (
            row.keep && plan.fetch_named(plan.str(row.source)).is_none(),
            "resource keep needs a session kept-answer store; remove keep",
        ),
        (
            row.initial.len != 0,
            "resource initial needs baked-answer argument identity; use a constant else empty value",
        ),
    ] {
        if unsupported {
            return Err(crate::list_maximum::without_carrier(
                plan, row.ty, plan.str(row.name), why,
            ));
        }
    }
    value(
        &exact_plan_analysis::resource_placeholder(plan, row, &[], false)
            .ok_or("resource placeholder has no source value representation")?,
    )
}
fn value(v: &exact_plan::Value) -> Checked<String> {
    use exact_plan::Value::*;
    Ok(match v {
        Number(n) if n.is_finite() => serde_json::to_string(n).map_err(|e| e.to_string())?,
        Number(_) => return Err("resource placeholder needs finite numbers".into()),
        Bool(b) => b.to_string(),
        Unit => "undefined".into(),
        Option(None) => "null".into(),
        Option(Some(v)) => value(v)?,
        List(items) | Record(items) => format!(
            "[{}]",
            items
                .iter()
                .map(value)
                .collect::<Checked<Vec<_>>>()?
                .join(",")
        ),
        v => quote(
            v.as_str()
                .ok_or("resource placeholder has no source value representation")?,
        ),
    })
}

/// The established one-key emitter is a specialization: only plans with an
/// item family need the runtime membership table and argument identities.
pub(crate) fn keyed(plan: &Plan) -> bool {
    plan.resources.iter().any(|r| !r.each.is_empty())
}

pub(crate) fn family_member(
    plan: &Plan,
    row: &exact_plan::ResourcesRow,
) -> Checked<exact_plan::ResourcesRow> {
    let mut member = row.clone();
    if !row.each.is_empty() {
        member.ty = plan
            .type_(row.ty)
            .elem
            .ok_or("resource each needs a list type")?;
        member.each = Default::default();
    }
    Ok(member)
}

pub(crate) fn keyed_row(plan: &Plan, row: &exact_plan::ResourcesRow) -> Checked<String> {
    let member = family_member(plan, row)?;
    let entries = if let Some((list, key)) = plan.resource_each(row) {
        format!(
            "{}.map(p0=>[{},p0])",
            crate::expr::expr(plan, list)?,
            crate::expr::expr(plan, key)?
        )
    } else {
        "[[\"\",undefined]]".into()
    };
    let initial = resource(plan, &member)?;
    let (args, carrier, input, origin) = if crate::app_data::esm::resource(plan, row) {
        (
            crate::app_data::esm::arguments(plan, row)?,
            "appMember:true".to_owned(),
            "v".to_owned(),
            String::new(),
        )
    } else {
        let source = plan
            .fetches
            .iter()
            .position(|f| plan.str(plan.sources[f.source.0 as usize].name) == plan.str(row.source))
            .ok_or("resource needs a declared source")?;
        if plan.fetches[source].params.len != row.args.len {
            return Err("resource source argument count".into());
        }
        let args = row
            .args
            .iter()
            .map(|a| crate::expr::expr(plan, plan.arg(a).expr))
            .collect::<Checked<Vec<_>>>()?
            .join(",");
        (
            args,
            format!("request:args=>requestFor({source},args)"),
            selected(plan, plan.fetches[source].pointer, "v"),
            format!(",origin:{}", quote(plan.str(plan.fetches[source].origin))),
        )
    };
    let gates = row
        .gate
        .iter()
        .map(|a| crate::expr::expr(plan, plan.arg(a).expr))
        .collect::<Checked<Vec<_>>>()?;
    let gate = crate::mutation::keyed_gate(&gates);
    Ok(format!(
        "{{each:{},entries:()=>{entries},members:[],initial:()=>{initial},value:{},pending:false,failed:false,failure:null,gate:{gate},args:p0=>[{args}],{carrier},decode:v=>{},source:{}{origin}}}",
        !row.each.is_empty(),
        if row.each.is_empty() {
            initial.as_str()
        } else {
            "[]"
        },
        decode(
            plan,
            member.ty,
            &input,
            Some(plan.str(row.name))
        )?,
        quote(plan.str(row.source))
    ))
}

/// The viewport resource is answered by the standalone document.
pub(crate) fn platform(plan: &Plan, row: &exact_plan::ResourcesRow) -> bool {
    plan.str(row.source) == exact_plan_analysis::viewport::SOURCE
}
pub(crate) fn platforms(plan: &Plan) -> bool {
    plan.resources.iter().any(|r| platform(plan, r))
}

/// Native and browser names share the runner's field inventory. An unavailable
/// browser fact is refused before publication rather than guessed.
pub(crate) fn omit_unread_viewport(plan: &mut exact_plan::Plan) {
    use exact_plan::Operand;
    let mut bodies = std::collections::BTreeSet::new();
    if crate::viewport_pointer::declared(plan) {
        plan.each_code(&mut |body| {
            bodies.insert((body.offset, body.len));
        });
    } else {
        bodies.insert((0, plan.code.len() as u32));
    }
    let code = bodies.into_iter().flat_map(|(start, len)| {
        exact_plan::bytecode::instructions(&plan.code[start as usize..(start + len) as usize])
            .map(move |instruction| instruction.map(|i| (start as usize, i)))
    });
    let Ok(code) = code.collect::<Result<Vec<_>, _>>() else {
        return;
    };
    let mut read = std::collections::BTreeSet::new();
    let mut references = Vec::new();
    for (start, i) in code {
        let mut offset = start + i.pc + 1;
        for (operand, arg) in i.op.operands().iter().zip(i.args) {
            if *operand == Operand::Idx("resources") {
                read.insert(arg as usize);
                references.push((offset, arg as usize));
            }
            offset += match operand {
                Operand::U8 | Operand::Enum(_) => 1,
                Operand::U16 => 2,
                Operand::F64 => 8,
                _ => 4,
            };
        }
    }
    read.extend(
        plan.resources
            .iter()
            .filter_map(|r| r.placeholder.map(|id| id.0 as usize)),
    );
    read.extend(
        plan.mutation_refreshes
            .iter()
            .map(|r| r.resource.0 as usize),
    );
    let mut next = 0_u32;
    let map = plan
        .resources
        .iter()
        .enumerate()
        .map(|(id, row)| {
            if read.contains(&id) || plan.str(row.source) != exact_plan_analysis::viewport::SOURCE {
                let index = next;
                next += 1;
                Some(index)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    for (offset, old) in references {
        plan.code.to_mut()[offset..offset + 4].copy_from_slice(&map[old].unwrap().to_le_bytes());
    }
    for row in &mut plan.resources {
        if let Some(id) = &mut row.placeholder {
            id.0 = map[id.0 as usize].unwrap();
        }
    }
    for row in &mut plan.mutation_refreshes {
        row.resource.0 = map[row.resource.0 as usize].unwrap();
    }
    let mut id = 0;
    plan.resources.retain(|_| {
        let keep = map[id].is_some();
        id += 1;
        keep
    });
}

pub(crate) fn viewport_admit(
    plan: &Plan,
    embedded: bool,
) -> Result<(), (exact_plan::StrId, String)> {
    for row in plan.resources.iter().filter(|r| platform(plan, r)) {
        if embedded {
            return Err((row.name, "an embedded mount does not measure itself yet; publish a standalone document to read viewport width and height".into()));
        }
        if viewport_placeholder(row) {
            return Err((row.name, VIEWPORT_PLACEHOLDER_REFUSAL.into()));
        }
        for field in plan.type_(row.ty).fields.iter() {
            let name = plan.str(plan.field(field).name);
            if matches!(name, "accessibilityTextSize" | "prefersReducedMotion")
                && plan.type_(plan.field(field).ty).kind != TypeKind::Bool
            {
                return Err((row.name, format!("declare viewport.{name} as bool")));
            }
            if !viewport_field(name) {
                return Err((
                    row.name,
                    format!(
                        "viewport.{name} is not provided on the web yet; use width, height or pointer, or remove this field until its web slice is provided"
                    ),
                ));
            }
        }
    }
    Ok(())
}
const VIEWPORT_PLACEHOLDER_REFUSAL: &str =
    "exactViewport cannot use a placeholder. Remove the else clause";

pub(crate) fn viewport_placeholder(row: &exact_plan::ResourcesRow) -> bool {
    row.placeholder.is_some() || row.placeholder_value.len != 0
}

pub(crate) fn viewport_field(name: &str) -> bool {
    viewport_size(name).is_some()
        || matches!(name, "pointer" | "accessibilityTextSize")
        || topology::Field::named(name).is_some()
}
fn viewport_size(name: &str) -> Option<&'static str> {
    match name {
        "width" => Some("Math.round(innerWidth)"),
        "height" => Some("Math.round(innerHeight)"),
        _ => None,
    }
}
#[cfg(test)]
mod viewport_tests {
    use super::*;
    #[test]
    fn seeded_unread_filter_and_resource_remapping_are_required() {
        let source = "type Window = {\n  width: number,\n}\nsource load() -> string:\n  url \"https://viewport.example/value\"\ncomponent App:\n  resource viewport = exactViewport() as shape Window\n  resource answer = load() as shape string\n  mutation save as shape string refreshes answer\n  view:\n    text answer\n";
        for seed in ["", "keep", "index"] {
            let mut plan = contract::compile(source).unwrap();
            if seed != "keep" {
                omit_unread_viewport(&mut plan);
            }
            if seed == "index" {
                plan.mutation_refreshes[0].resource.0 += 1;
            }
            let accepted = plan.resources.len() == 1
                && plan.mutation_refreshes[0].resource.0 == 0
                && plan.redecode().is_ok();
            assert_eq!(
                accepted,
                seed.is_empty(),
                "unread resource or stale reference: {seed}"
            );
        }
    }
    #[test]
    fn seeded_viewport_runtime_hooks_refuse_missing_or_duplicate_anchors() {
        let compiled =
            contract::compile(include_str!("../tests/fixtures/viewport/data.contract")).unwrap();
        let plan = Plan::new(&compiled);
        let runtime = crate::mutation::full_transaction();
        assert!(platform_wire(&plan, runtime.clone()).is_ok());
        for anchor in [
            "if(hidden)return 'OwnerGone';if(entry.status!==",
            "resources.forEach((r,index)=>{if(!r.enabled)",
            "resources:resources.map(r=>({...r}))",
        ] {
            for replacement in [String::new(), format!("{anchor}{anchor}")] {
                assert!(
                    platform_wire(&plan, runtime.replace(anchor, &replacement)).is_err(),
                    "{anchor}"
                );
            }
        }
    }
    #[test]
    fn viewport_paint_guard_is_a_standalone_script() {
        let compiled =
            contract::compile(include_str!("../tests/fixtures/viewport/data.contract")).unwrap();
        let plan = Plan::new(&compiled);
        let guarded = paint_guard(&plan, true, None).unwrap();
        assert!(guarded.starts_with("<script>"));
        assert!(guarded.ends_with("</script>"));
        let seed = paint_guard(&plan, false, None).unwrap_err();
        assert!(seed.contains("publish a standalone document"));
    }
    #[test]
    fn viewport_mixed_reads_retain_comparisons_and_exclude_unread_fields() {
        let compiled=contract::compile("type Window = {\n  width: number,\n  height: number,\n}\ncomponent App:\n  resource viewport = exactViewport() as shape Window\n  view:\n    column:\n      text (viewport.width >= 640 ? \"Wide\" : \"Narrow\")\n      text `${viewport.height}`\n").unwrap();
        let plan = Plan::new(&compiled);
        let row = platform_row(&plan, &plan.resources[0]).unwrap();
        assert!(
            row.contains("key:v=>JSON.stringify([v[0]>=640,v[1]])"),
            "{row}"
        );
    }
}

#[cfg(test)]
#[test]
fn page_source_decoder_refuses_unknown_checked_enum_members() {
    let source = r#"type Reply = {
  status: enum<"open", "closed">,
  verified: bool,
}

source getReply() -> Reply:
  url "https://sources.example/reply"

component App:
  resource reply = getReply() as shape Reply
  view:
    text reply.status
"#;
    let compiled = contract::compile(source).unwrap();
    let plan = Plan::new(&compiled);
    assert!(extended(&plan));
    let ty = plan.resources[0].ty;
    let status = plan.fields[plan.type_(ty).fields.iter().next().unwrap().0 as usize].ty;
    assert!(exact_plan::Value::str("open").conforms(&compiled, status));
    assert!(!exact_plan::Value::str("outside").conforms(&compiled, status));
    for status in ["\"outside\"", "42"] {
        let answer = exact_data_seam::Outcome::Response(exact_data_seam::Response {
            status: 200,
            headers: vec![],
            body: format!("{{\"status\":{status},\"verified\":true}}").into_bytes(),
        });
        let error =
            exact_data_seam::fetches::decode_source_reply(&compiled, ty, "getReply", answer)
                .unwrap_err();
        assert!(
            matches!(error, exact_data_seam::DataError::Failed(code, _, _) if code.name() == "shape"),
            "{error:?}"
        );
    }
    let decoder = decode(&plan, ty, "answer", Some("reply")).unwrap();
    let script = format!(
        "{}\nconst decode = answer => {decoder};
        const good = decode({{status:'open',verified:true}});
        if(good[0]!=='open' || good[1]!==true) throw Error('control did not decode');
        for(const status of ['outside',42]) {{
            let refused=false;
            try {{
                decode({{status,verified:true}});
            }} catch(error) {{
                if(!error.message.includes('status')) throw error;
                refused=true;
            }}
            if(!refused)throw Error('accepted an invalid enum member: '+status);
        }}
        ",
        helpers(&plan)
    );
    let output = std::process::Command::new("bun")
        .args(["-e", &script])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
