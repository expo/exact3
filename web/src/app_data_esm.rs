//! Plain browser ESM carrier for general `app.ts` modules (`LLP 1208` D1/D5, `P9`).
//!
//! Parses `app.ts` with `oxc_parser`, checks static purity and declared exports, strips TypeScript
//! type syntax to valid browser ESM (zero external `esbuild`/`tsc` dependency), emits a
//! content-hashed `.mjs` asset, and wires opt-in transactional resource evaluation with 0 B cost
//! for plans that do not carry an ESM `app.ts` module.
use crate::{plan::Plan, resource::quote};
use exact_plan::{ResourcesRow, TypeKind, TypesId};
use oxc_ast::{ast, AstKind};
use oxc_span::{GetSpan, SourceType};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const MAX_ESM_BYTES: usize = 256 * 1024;

const FORBIDDEN_GLOBALS: &[&str] = &[
    "Date",
    "localStorage",
    "sessionStorage",
    "indexedDB",
    "fetch",
    "XMLHttpRequest",
    "WebSocket",
    "EventSource",
    "navigator",
    "window",
    "document",
    "location",
    "history",
    "performance",
    "crypto",
    "eval",
    "Function",
    "setTimeout",
    "setInterval",
    "requestAnimationFrame",
    "queueMicrotask",
    "Worker",
    "SharedWorker",
    "BroadcastChannel",
    "process",
    "Bun",
    "Deno",
    "require",
    "globalThis",
    "self",
    "top",
    "parent",
    "frames",
];

#[derive(Clone, Default)]
pub(crate) struct AppModule {
    /// Emitted asset path (e.g. `"assets/app.<hash12>.mjs"`) when an ESM carrier is active.
    pub(crate) asset_path: String,
    /// Declared app-source names backed by `app.ts`.
    pub(crate) exports: BTreeSet<String>,
    /// Emitted JavaScript bytes for `asset_path`.
    pub(crate) js_bytes: Vec<u8>,
}

impl AppModule {
    pub(crate) fn enabled(&self) -> bool {
        !self.asset_path.is_empty()
    }

    pub(crate) fn has_source(&self, name: &str) -> bool {
        self.exports.contains(name)
    }
}

/// True when `row` is answered by the bundled browser ESM `app.ts` carrier.
pub(crate) fn resource(plan: &Plan, row: &ResourcesRow) -> bool {
    plan.facts.app_module.enabled() && plan.facts.app_module.has_source(plan.str(row.source))
}

/// True when `plan` has any ESM-backed `app.ts` resources.
pub(crate) fn enabled(plan: &Plan) -> bool {
    plan.facts.app_module.enabled()
}

/// Parse, statically admit, and strip TypeScript syntax from `bytes` into plain browser ESM.
pub(crate) fn prepare(
    source_bytes: &[u8],
    required_exports: &[String],
) -> Result<AppModule, String> {
    if source_bytes.len() > MAX_ESM_BYTES {
        return Err(format!("app.ts exceeds {} KiB limit", MAX_ESM_BYTES / 1024));
    }
    let source =
        std::str::from_utf8(source_bytes).map_err(|_| "app.ts must be valid UTF-8".to_owned())?;
    let js = transpile_and_admit(source, required_exports)?;
    let js_bytes = js.into_bytes();
    let mut hasher = Sha256::new();
    hasher.update(b"exact-web-app-esm-v1\0");
    hasher.update(&js_bytes);
    let hash = format!("{:x}", hasher.finalize());
    let asset_path = format!("assets/app.{}.mjs", &hash[..12]);
    Ok(AppModule {
        asset_path,
        exports: required_exports.iter().cloned().collect(),
        js_bytes,
    })
}

fn transpile_and_admit(source: &str, required_exports: &[String]) -> Result<String, String> {
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, source, SourceType::ts()).parse();
    if let Some(error) = parsed.diagnostics.first() {
        return Err(format!("app.ts failed to parse: {error}"));
    }

    let mut exports = BTreeSet::new();
    let mut remove: Vec<(usize, usize)> = Vec::new();
    let mut replace: Vec<(usize, usize, String)> = Vec::new();

    for stmt in &parsed.program.body {
        match stmt {
            ast::Statement::ImportDeclaration(import) => {
                if import.import_kind.is_type() {
                    let sp = import.span();
                    remove.push((sp.start as usize, sp.end as usize));
                } else {
                    return Err("app.ts imports are not admitted in static web ESM".into());
                }
            }
            ast::Statement::ExportAllDeclaration(_) | ast::Statement::ExportFromDeclaration(_) => {
                return Err("app.ts re-exports are not admitted in static web ESM".into());
            }
            ast::Statement::ExportDefaultDeclaration(_) => {
                return Err("app.ts must use named exports matching Contract resources".into());
            }
            ast::Statement::VariableDeclaration(decl) => {
                if decl.kind != ast::VariableDeclarationKind::Const {
                    return Err(
                        "top-level mutable state (`let`/`var`) is forbidden in app.ts".into(),
                    );
                }
            }
            ast::Statement::ExportDeclaration(decl) => match &decl.declaration {
                ast::Declaration::TSTypeAliasDeclaration(_)
                | ast::Declaration::TSInterfaceDeclaration(_) => {
                    let sp = decl.span();
                    remove.push((sp.start as usize, sp.end as usize));
                }
                ast::Declaration::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        exports.insert(id.name.as_str().to_owned());
                    }
                }
                ast::Declaration::VariableDeclaration(v) => {
                    if v.kind != ast::VariableDeclarationKind::Const {
                        return Err(
                            "top-level mutable state (`let`/`var`) is forbidden in app.ts".into(),
                        );
                    }
                    for d in &v.declarations {
                        if let ast::BindingPattern::BindingIdentifier(id) = &d.id {
                            exports.insert(id.name.as_str().to_owned());
                        }
                    }
                }
                ast::Declaration::ClassDeclaration(_) => {}
                _ => {
                    return Err("unsupported TypeScript declaration in app.ts".into());
                }
            },
            ast::Statement::ExportNamedDeclaration(decl) => {
                if decl.export_kind.is_type() {
                    let sp = decl.span();
                    remove.push((sp.start as usize, sp.end as usize));
                    continue;
                }
                for spec in &decl.specifiers {
                    if !spec.export_kind.is_type() {
                        exports.insert(spec.exported.name().as_str().to_owned());
                    }
                }
            }
            ast::Statement::TSTypeAliasDeclaration(d) => {
                let sp = d.span();
                remove.push((sp.start as usize, sp.end as usize));
            }
            ast::Statement::TSInterfaceDeclaration(d) => {
                let sp = d.span();
                remove.push((sp.start as usize, sp.end as usize));
            }
            ast::Statement::TSEnumDeclaration(_)
            | ast::Statement::TSNamespaceDeclaration(_)
            | ast::Statement::TSGlobalDeclaration(_)
            | ast::Statement::TSImportEqualsDeclaration(_)
            | ast::Statement::TSExportAssignment(_)
            | ast::Statement::TSNamespaceExportDeclaration(_) => {
                return Err("unsupported TypeScript declaration in app.ts".into());
            }
            _ => {}
        }
    }

    for name in required_exports {
        if !exports.contains(name) {
            return Err(format!("app.ts does not export `{name}`"));
        }
    }

    let built = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program);
    let semantic = &built.semantic;
    let scoping = semantic.scoping();

    // Reject unresolved references to forbidden/impure host globals.
    for (name, _) in scoping.root_unresolved_references() {
        let ident = name.as_str();
        if FORBIDDEN_GLOBALS.contains(&ident) {
            return Err(format!("app.ts references forbidden global `{ident}`"));
        }
    }

    for node in semantic.nodes().iter() {
        match node.kind() {
            AstKind::StaticMemberExpression(m) => {
                if let ast::Expression::Identifier(obj) = &m.object {
                    if obj.name == "Math" && m.property.name == "random" {
                        return Err("app.ts cannot call `Math.random`".into());
                    }
                }
                if matches!(m.property.name.as_str(), "constructor" | "__proto__") {
                    return Err(format!(
                        "app.ts cannot access property `{}`",
                        m.property.name
                    ));
                }
            }
            AstKind::ImportExpression(_) => {
                return Err("dynamic import is forbidden in app.ts".into());
            }
            AstKind::TSTypeAnnotation(ann) => {
                let sp = ann.span();
                remove.push((sp.start as usize, sp.end as usize));
            }
            AstKind::TSTypeParameterDeclaration(tp) => {
                let sp = tp.span();
                remove.push((sp.start as usize, sp.end as usize));
            }
            AstKind::TSTypeParameterInstantiation(tp) => {
                let sp = tp.span();
                remove.push((sp.start as usize, sp.end as usize));
            }
            AstKind::TSAsExpression(as_expr) => {
                let inner_end = as_expr.expression.span().end as usize;
                let outer_end = as_expr.span().end as usize;
                remove.push((inner_end, outer_end));
            }
            AstKind::TSSatisfiesExpression(sat) => {
                let inner_end = sat.expression.span().end as usize;
                let outer_end = sat.span().end as usize;
                remove.push((inner_end, outer_end));
            }
            AstKind::TSNonNullExpression(nn) => {
                let inner_end = nn.expression.span().end as usize;
                let outer_end = nn.span().end as usize;
                remove.push((inner_end, outer_end));
            }
            AstKind::TSTypeAssertion(ta) => {
                let outer_start = ta.span().start as usize;
                let inner_start = ta.expression.span().start as usize;
                remove.push((outer_start, inner_start));
            }
            AstKind::FormalParameter(param) => {
                if param.optional {
                    let pat_end = param.pattern.span().end as usize;
                    if let Some(q) = source[pat_end..param.span().end as usize].find('?') {
                        remove.push((pat_end + q, pat_end + q + 1));
                    }
                }
            }
            AstKind::ObjectProperty(prop) => {
                let _ = prop;
            }
            AstKind::ExportNamedDeclaration(decl) if !decl.export_kind.is_type() => {
                let has_type_spec = decl.specifiers.iter().any(|s| s.export_kind.is_type());
                if has_type_spec {
                    let value_specs: Vec<String> = decl
                        .specifiers
                        .iter()
                        .filter(|s| !s.export_kind.is_type())
                        .map(|s| {
                            let local = s.local.name();
                            let exp = s.exported.name();
                            if local == exp {
                                local.to_string()
                            } else {
                                format!("{local} as {exp}")
                            }
                        })
                        .collect();
                    let sp = decl.span();
                    if value_specs.is_empty() {
                        remove.push((sp.start as usize, sp.end as usize));
                    } else {
                        replace.push((
                            sp.start as usize,
                            sp.end as usize,
                            format!("export {{{}}};", value_specs.join(",")),
                        ));
                    }
                }
            }
            _ => {}
        }
    }

    let js = apply_edits(source, remove, replace);

    // Fail-closed: verify stripped output parses cleanly as standard browser ESM.
    let js_alloc = oxc_allocator::Allocator::default();
    let check = oxc_parser::Parser::new(&js_alloc, &js, SourceType::mjs()).parse();
    if let Some(error) = check.diagnostics.first() {
        return Err(format!("transpiled app.ts is not valid ESM: {error}"));
    }
    Ok(js)
}

fn apply_edits(
    source: &str,
    mut remove: Vec<(usize, usize)>,
    replace: Vec<(usize, usize, String)>,
) -> String {
    let mut edits: Vec<(usize, usize, String)> = replace;
    remove.sort_unstable();
    for (s, e) in remove {
        if s < e {
            edits.push((s, e, String::new()));
        }
    }
    edits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    let mut merged: Vec<(usize, usize, String)> = Vec::new();
    for (s, e, rep) in edits {
        if let Some(last) = merged.last_mut() {
            if s < last.1 {
                // Nested removal inside an outer removal/replacement: keep the outer edit.
                if e > last.1 && last.2.is_empty() && rep.is_empty() {
                    last.1 = e;
                }
                continue;
            }
        }
        merged.push((s, e, rep));
    }
    let mut out = String::with_capacity(source.len());
    let mut at = 0usize;
    for (s, e, rep) in merged {
        out.push_str(&source[at..s]);
        out.push_str(&rep);
        at = e;
    }
    out.push_str(&source[at..]);
    out
}

/// Convert a Contract positional-array value expression into the JS object/value form expected by `app.ts`.
fn encode_arg(plan: &Plan, ty: TypesId, value: &str, depth: usize) -> Result<String, String> {
    if depth > 32 {
        return Err("app.ts argument type nests deeper than 32".into());
    }
    let row = plan.type_(ty);
    Ok(match row.kind {
        TypeKind::Number | TypeKind::Bool | TypeKind::String | TypeKind::Unit => value.into(),
        TypeKind::Option => {
            let elem = row.elem.ok_or("option element")?;
            let inner = encode_arg(plan, elem, "v", depth + 1)?;
            if inner == "v" {
                value.into()
            } else {
                format!("(v=>v==null?null:{inner})({value})")
            }
        }
        TypeKind::List => {
            let elem = row.elem.ok_or("list element")?;
            let inner = encode_arg(plan, elem, "v", depth + 1)?;
            if inner == "v" {
                value.into()
            } else {
                format!("({value}).map(v=>{inner})")
            }
        }
        TypeKind::Record => {
            let fields = row
                .fields
                .iter()
                .enumerate()
                .map(|(idx, fid)| {
                    let f = plan.field(fid);
                    let k = quote(plan.str(f.name));
                    let v = encode_arg(plan, f.ty, &format!("v[{idx}]"), depth + 1)?;
                    Ok(format!("{k}:{v}"))
                })
                .collect::<Result<Vec<_>, String>>()?
                .join(",");
            format!("(v=>({{{fields}}}))({value})")
        }
    })
}

/// Emit the `resources[i]` table entry for a resource backed by `app.ts` ESM.
pub(crate) fn resource_row(plan: &Plan, row: &ResourcesRow) -> Result<String, String> {
    let initial = crate::resource::sources::resource(plan, row)?;
    let source_name = plan.str(row.source);
    let source_row = plan
        .sources
        .iter()
        .find(|s| plan.str(s.name) == source_name)
        .ok_or("app.ts resource source declaration")?;
    let encoded_args = row
        .args
        .iter()
        .enumerate()
        .map(|(i, arg_id)| {
            let raw = crate::expr::expr(plan, plan.arg(arg_id).expr)?;
            if let Some(pid) = source_row.params.iter().nth(i) {
                let pty = plan.source_params[pid.0 as usize].ty;
                encode_arg(plan, pty, &raw, 0)
            } else {
                Ok(raw)
            }
        })
        .collect::<Result<Vec<_>, String>>()?
        .join(",");
    let gates = row
        .gate
        .iter()
        .map(|a| crate::resource::expr(plan, plan.arg(a).expr))
        .collect::<Result<Vec<_>, _>>()?;
    let decode = crate::resource::decode(plan, row.ty, "v", Some(plan.str(row.name)))?;
    Ok(format!(
        "{{appEsm:{},value:{initial},pending:false,failed:false,failure:null,active:null,args:()=>[{encoded_args}],lastKey:null,seq:0,gate:{},decode:v=>{decode},source:{}}}",
        quote(source_name),
        crate::mutation::resource_gate(&gates, &initial),
        quote(source_name),
    ))
}

/// Emit the lazy ESM loader & dispatcher for `app.ts` resources (`0 B` when unused).
pub(crate) fn runtime(plan: &Plan) -> String {
    if !enabled(plan) {
        return String::new();
    }
    let url = quote(&format!("/{}", plan.facts.app_module.asset_path));
    format!(
        "let $appMod=null,$appModP=null;\
         function $appLoad(){{return $appMod?Promise.resolve($appMod):($appModP??=import({url}).then(m=>($appMod=m)));}}\
         function appEsmSync(){{\
           for(let i=0;i<resources.length;i++){{\
             const row=resources[i];\
             if(!row.appEsm)continue;\
             const enabled=row.gate();\
             if(!enabled){{row.enabled=false;row.pending=false;row.failed=false;row.failure=null;row.lastKey=null;row.seq++;continue;}}\
             const args=row.args(),key=JSON.stringify(args);\
             if(row.enabled&&!forced.has(i)&&row.lastKey===key)continue;\
             row.enabled=true;row.lastKey=key;\
             const seq=++row.seq,fnName=row.appEsm;\
             const settle=(ok,val)=>{{if(hidden||row.seq!==seq)return;turn(()=>{{if(row.seq!==seq)return;row.pending=false;if(ok){{try{{row.value=row.decode(val);row.failed=false;row.failure=null;}}catch(e){{row.failed=true;row.failure=['shape',fnName+': '+e.message,''];}}}}else{{row.failed=true;row.failure=['error',fnName+': '+String(val?.message??val),''];}}}});}};\
             if($appMod){{\
               try{{\
                 const fn=$appMod[fnName];\
                 if(typeof fn!=='function')throw Error('missing export '+fnName);\
                 const out=fn(...args);\
                 if(out&&typeof out.then==='function'){{row.pending=true;row.failed=false;row.failure=null;out.then(v=>settle(true,v),e=>settle(false,e));}}\
                 else{{try{{row.value=row.decode(out);row.pending=false;row.failed=false;row.failure=null;}}catch(de){{row.pending=false;row.failed=true;row.failure=['shape',fnName+': '+de.message,''];}}}}\
               }}catch(e){{row.pending=false;row.failed=true;row.failure=['error',fnName+': '+String(e?.message??e),''];}}\
             }}else{{\
               row.pending=true;row.failed=false;row.failure=null;\
               $appLoad().then(m=>{{\
                 const fn=m[fnName];\
                 if(typeof fn!=='function')throw Error('missing export '+fnName);\
                 return fn(...args);\
               }}).then(v=>settle(true,v),e=>settle(false,e));\
             }}\
           }}\
         }}"
    )
}

/// Wire `appEsmSync()` into `mutation.js` gates so ESM resources evaluate on boot, state changes,
/// and forced refreshes while fetch gates skip `row.appEsm` rows.
pub(crate) fn wire(plan: &Plan, mut runtime: String, delivery: bool) -> Result<String, String> {
    if !enabled(plan) {
        return Ok(runtime);
    }
    let replace = crate::active::events::replace_once;
    if delivery && !crate::resource::sources::keyed(plan) {
        if runtime.contains("r.enabled=enabled;r.pending=enabled;") {
            runtime = replace(
                &runtime,
                "r.enabled=enabled;r.pending=enabled;",
                "if(r.appEsm)continue;r.enabled=enabled;r.pending=enabled;",
            )?;
        }
        if runtime.contains("resources.forEach((r,index)=>{if(!r.enabled)") {
            runtime = replace(
                &runtime,
                "resources.forEach((r,index)=>{if(!r.enabled)",
                "resources.forEach((r,index)=>{if(r.appEsm)return;if(!r.enabled)",
            )?;
        }
        if runtime.contains("forced.clear();}") {
            runtime = runtime.replacen("forced.clear();}", "appEsmSync();forced.clear();}", 1);
        }
    }
    Ok(runtime)
}

/// Wire `appEsmSync()` into routed `routeGates()` in `head` when present.
pub(crate) fn wire_route_gates(mut head: String) -> String {
    if head.contains("function routeGates(") {
        head = head.replacen(
            "for(const [index,row]of resources.entries()){",
            "for(const [index,row]of resources.entries()){if(row.appEsm)continue;",
            1,
        );
        head = head.replacen("forced.clear();", "appEsmSync();forced.clear();", 1);
    }
    head
}

/// Check that all `app.ts` resource rows are supported by the browser ESM carrier.
pub(crate) fn admit_resources(plan: &exact_plan::Plan, names: &[String]) -> Result<(), String> {
    let wrapped = Plan::new(plan);
    for row in &plan.resources {
        let src = plan.str(row.source);
        if !names.iter().any(|n| n == src) {
            continue;
        }
        if !row.each.is_empty() {
            return Err("per-item `each` app.ts resources are not supported on static web".into());
        }
        crate::resource::sources::resource(&wrapped, row)?;
    }
    Ok(())
}

/// Build-time helper: collect emitted ESM asset into the publication's `assets` map.
pub(crate) fn attach_asset(plan: &Plan, assets: &mut BTreeMap<String, Vec<u8>>) {
    if enabled(plan) {
        assets.insert(
            plan.facts.app_module.asset_path.clone(),
            plan.facts.app_module.js_bytes.clone(),
        );
    }
}
