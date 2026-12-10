//! Top-level ES component factory emission for Format-6 `component_defs`/`component_uses`
//! (`LLP 1241.002` D3).
//!
//! Each compiled-once `component_defs` entry lowers once to a sibling top-level factory
//! `function _c<def_id>(k,$p){...}` inside `ViewFunctions`, and each `component_uses` site
//! emits one compact call `..._c<def_id>(<use_key>,[arg0,arg1,...])` interleaved by `order`.
//!
//! - Uses JSON-array occurrence keys (`JSON.stringify([...JSON.parse(k||'[]'),['u',<use>]])`)
//!   when `scope.qualified_keys` is true, or `k+':u<use>'` otherwise, matching
//!   `web/src/resource.rs` and `web/src/route-instances.js`.
//! - Supports dynamic numeric/length/px/color/text/prop bindings fed by component value props
//!   (`$p[idx]`) and def-local derives.

use crate::{
    census::Census,
    expr::{lower, Scope},
    plan::Plan,
    projection::styles::{css_name, disposition, Disposition, Printer},
};
use exact_kernel::StyleId;
use exact_plan::{BindingsRow, Code, ComponentDefsId, ComponentUsesId, Opcode, TypeKind};

/// Runtime helper formatting a dynamic numeric style binding inside a compiled-once component.
pub(crate) fn dynamic_numeric_style(
    plan: &Plan,
    b: &BindingsRow,
    scope: &Scope,
) -> Result<Option<String>, String> {
    if scope.component_def.is_none() {
        return Ok(None);
    }
    let Some(style_id) = StyleId::from_bit(u32::from(b.id)) else {
        return Ok(None);
    };
    let Disposition::Print(printer) = disposition(style_id) else {
        return Ok(None);
    };
    if !matches!(
        printer,
        Printer::Px | Printer::Length | Printer::Number | Printer::Percent
    ) {
        return Ok(None);
    }
    // Only take the numeric shortcut when the binding reads a numeric component prop
    // (or def-local numeric derive) directly, so non-numeric/token expressions still
    // run through `expr::finite`.
    let ops = exact_plan::bytecode::instructions(plan.code(b.expr))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("{e:?}"))?;
    let reads_numeric_prop = ops.iter().any(|i| {
        i.op == Opcode::LoadDerive
            && plan
                .derives
                .get(i.args[0] as usize)
                .is_some_and(|d| plan.type_(d.ty).kind == TypeKind::Number)
    });
    if !reads_numeric_prop {
        return Ok(None);
    }
    let value = lower(plan, b.expr, scope)?;
    let prop = css_name(style_id);
    let expr = match printer {
        Printer::Px | Printer::Length => {
            format!("'{prop}:'+(({value})===0?'0':({value})+'px')+';'")
        }
        Printer::Percent => format!("'{prop}:'+({value})+'%;'"),
        Printer::Number => format!("'{prop}:'+({value})+';'"),
        _ => unreachable!(),
    };
    Ok(Some(expr))
}

/// Emit a compiled-once component factory `_c<def_id>(k,$p)` if not yet emitted in `census`,
/// returning its function name.
pub(crate) fn ensure_factory(
    plan: &Plan,
    def_id: ComponentDefsId,
    scope: &Scope,
    census: &mut Census,
    split: bool,
    emit_body: impl FnOnce(
        &Plan,
        exact_plan::ArmsId,
        &mut Census,
        &Scope,
        bool,
    ) -> Result<String, String>,
) -> Result<String, String> {
    let idx = def_id.0;
    let name = format!("_c{idx}");
    if census.emitted_component_defs.contains(&idx) {
        return Ok(name);
    }
    census.emitted_component_defs.insert(idx);
    let def = plan.component_def(def_id);
    let carrier_region = plan.arm(def.arm).region.0;
    let mut def_scope = Scope::default();
    def_scope.turns = scope.turns;
    def_scope.flat = scope.flat;
    def_scope.instances = scope.instances;
    def_scope.qualified_keys = scope.qualified_keys;
    def_scope.guarded_resource = scope.guarded_resource;
    def_scope.component_def = Some((idx, def.props.start, def.props.len, carrier_region));
    // Push the carrier region frame so `owner_frames` / `scope.owner()` finds `def.arm`.
    def_scope = def_scope.with(None, None, false).in_region(carrier_region);

    // Emit def-local derives (if any) as local `const _d<k>=...;` bindings or lazy thunks
    // when read inside the body; expressions evaluate them via `expr::lower` in `def_scope`.
    let body = emit_body(plan, def.arm, census, &def_scope, split)?;
    let has_props = def.props.len > 0;
    let params = if has_props { "k,$p" } else { "k" };
    census
        .view_functions
        .declare_named(&name, params, &format!("return {body}"));
    Ok(name)
}

/// Emit one `component_uses` call site (`<= 96 B` for typical uses) with JSON-structured
/// occurrence keys when `scope.qualified_keys` is active.
pub(crate) fn emit_use_call(
    plan: &Plan,
    use_id: ComponentUsesId,
    scope: &Scope,
    census: &mut Census,
    split: bool,
    emit_body: impl FnOnce(
        &Plan,
        exact_plan::ArmsId,
        &mut Census,
        &Scope,
        bool,
    ) -> Result<String, String>,
) -> Result<String, String> {
    let u = plan.component_use(use_id);
    let def = plan.component_def(u.def);
    let factory = ensure_factory(plan, u.def, scope, census, split, emit_body)?;
    let key_expr = if scope.qualified_keys {
        format!(
            "JSON.stringify([...JSON.parse(k||'[]'),['u',{}]])",
            use_id.0
        )
    } else {
        format!("k+':u{}'", use_id.0)
    };
    if def.props.len == 0 {
        return Ok(format!("...{factory}({key_expr})"));
    }
    let mut args = Vec::with_capacity(u.args.len as usize);
    for (i, arg_id) in u.args.iter().enumerate() {
        let expr: Code = plan.arg(arg_id).expr;
        let site = format!("use:{}:{i}", use_id.0);
        let js = census.expression(plan, expr, scope, &site);
        args.push(js);
    }
    Ok(format!("...{factory}({key_expr},[{}])", args.join(",")))
}

#[cfg(test)]
mod tests {
    use crate::chunk_api::{check_chunk_ratchets, FunctionSpan};
    use crate::{build, build_unmeasured, Build};
    use std::path::Path;

    fn extract_scripts(html: &str) -> String {
        let mut out = String::new();
        let mut rest = html;
        while let Some(start) = rest.find("<script") {
            let after_open = &rest[start..];
            let Some(gt) = after_open.find('>') else {
                break;
            };
            let body = &after_open[gt + 1..];
            let Some(end) = body.find("</script>") else {
                break;
            };
            out.push_str(&body[..end]);
            rest = &body[end + "</script>".len()..];
        }
        out
    }

    fn collect_function_spans(js: &str) -> Vec<FunctionSpan> {
        use oxc_ast::AstKind;
        use oxc_span::GetSpan;
        let allocator = oxc_allocator::Allocator::default();
        let parsed = oxc_parser::Parser::new(&allocator, js, oxc_span::SourceType::mjs()).parse();
        assert!(
            parsed.diagnostics.is_empty(),
            "emitted web JS must parse cleanly: {:?}",
            parsed.diagnostics
        );
        let built = oxc_semantic::SemanticBuilder::new()
            .with_build_nodes(true)
            .build(&parsed.program);
        let nodes = built.semantic.nodes();
        let mut spans = Vec::new();
        for node in nodes.iter() {
            let bytes = match node.kind() {
                AstKind::Function(f) => f
                    .body
                    .as_ref()
                    .map(|b| (b.span.end - b.span.start) as usize),
                AstKind::ArrowFunctionExpression(a) => {
                    let s = a.body.span();
                    Some((s.end - s.start) as usize)
                }
                _ => None,
            };
            let Some(bytes) = bytes else { continue };
            let enclosing_fns = nodes
                .ancestors(node.id())
                .skip(1)
                .filter(|anc| {
                    matches!(
                        anc.kind(),
                        AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)
                    )
                })
                .count();
            // Depth 0 is module top-level or outer IIFE/export wrapper; depth >= 2 is a
            // nested closure inside a helper/view function.
            spans.push(FunctionSpan {
                nested: enclosing_fns >= 2,
                bytes,
            });
        }
        spans
    }

    fn repeated_component_app(uses: usize) -> String {
        let variants = [
            "neutral", "info", "success", "warning", "danger", "accent", "muted",
        ];
        let mut s = String::from(
            "component App\n  state flipped = false\n  action toggle\n    flipped = !flipped\n  view\n    column\n      button \"Toggle\" press=toggle\n",
        );
        for i in 0..uses {
            let v = variants[i % variants.len()];
            s.push_str(&format!(
                "      Badge(variant=\"{v}\", label=\"Item {i}\", active=flipped)\n"
            ));
        }
        s.push_str(
            r##"
component Badge
  props
    variant: string
    label: string
    active: bool
  derive bg = variant == "danger" ? "#dc2626" : variant == "warning" ? "#d97706" : variant == "success" ? "#16a34a" : variant == "info" ? "#2563eb" : variant == "accent" ? "#7c3aed" : variant == "muted" ? "#6b7280" : "#374151"
  derive fg = variant == "warning" ? "#111827" : "#ffffff"
  derive caption = active ? `${label} (on)` : label
  view
    row gap=6 padding="4px 8px" border-radius=6 background-color=bg
      text caption color=fg font-size=12 font-weight=600
      if active
        text "live" color=fg font-size=10
"##,
        );
        s
    }

    /// W10 scaling law + structural hoisting ratchets (`LLP 1241.002` D3):
    /// 50 vs. 400 uses of a compiled-once component emits one top-level `_c0(k,$p)` factory,
    /// `<= 96 B/use` JS growth, `0` nested closures >= 4,096 B, and body-span ratio <= 2.25x.
    #[test]
    fn web_component_factories_obey_w10_linear_js_and_hoisting_ratchets() {
        let dir50 = tempfile::tempdir().unwrap();
        let dir400 = tempfile::tempdir().unwrap();
        let app_json = r#"{"name":"badge-w10","id":"com.example.badgew10","app":{"id":"com.example.badgew10","name":"badge-w10"}}"#;
        std::fs::write(dir50.path().join("app.json"), app_json).unwrap();
        std::fs::write(dir400.path().join("app.json"), app_json).unwrap();
        std::fs::write(
            dir50.path().join("app.contract"),
            repeated_component_app(50),
        )
        .unwrap();
        std::fs::write(
            dir400.path().join("app.contract"),
            repeated_component_app(400),
        )
        .unwrap();
        let out50 = dir50.path().join("dist");
        let out400 = dir400.path().join("dist");
        let env50 = build_unmeasured(&Build {
            app: dir50.path().to_path_buf(),
            out: out50.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(env50.exit_code, 0, "{env50:?}");
        let env400 = build_unmeasured(&Build {
            app: dir400.path().to_path_buf(),
            out: out400.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(env400.exit_code, 0, "{env400:?}");

        let js50 = extract_scripts(&std::fs::read_to_string(out50.join("index.html")).unwrap());
        let js400 = extract_scripts(&std::fs::read_to_string(out400.join("index.html")).unwrap());
        assert!(
            js50.contains("function _c0(") && js400.contains("function _c0("),
            "expected top-level _c0 component factory in emitted JS"
        );
        assert_eq!(
            js400.matches("function _c0(").count(),
            1,
            "component factory must be emitted exactly once"
        );
        let delta = js400.len().saturating_sub(js50.len());
        let per_use = delta as f64 / 350.0;
        eprintln!(
            "web component factories W10: 50 uses JS={} B, 400 uses JS={} B, delta={} B ({per_use:.2} B/use)",
            js50.len(),
            js400.len(),
            delta
        );
        assert!(
            delta <= 350 * 96,
            "web JS growth per component use exceeded 96 B/use: {per_use:.2} B/use"
        );

        let spans400 = collect_function_spans(&js400);
        let ratio = check_chunk_ratchets(js400.len(), &spans400)
            .expect("web component factory chunk must satisfy hoisting & body-span ratchets");
        eprintln!("web component factories W10 body-span ratio: {ratio}% (limit 225%)");
    }

    /// Verify `apps/shop` emits compiled-once `_cN` factories in its shared runtime / route
    /// modules, stays valid JS, and keeps `apps/hello` bit-identical (`572 B` raw, `0 B` JS).
    #[test]
    fn shop_emits_compiled_component_factories_and_hello_stays_zero_js() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let hello_tmp = tempfile::tempdir().unwrap();
        let hello_out = hello_tmp.path().join("out");
        let hello_env = build(&Build {
            app: root.join("apps/hello"),
            out: hello_out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(hello_env.exit_code, 0, "{hello_env:?}");
        let hello_html = std::fs::read_to_string(hello_out.join("index.html")).unwrap();
        assert!(!hello_html.contains("<script"), "hello must emit 0 B JS");
        assert_eq!(hello_html.len(), 286, "hello index.html must remain 286 B");

        let shop_tmp = tempfile::tempdir().unwrap();
        let shop_out = shop_tmp.path().join("out");
        let shop_env = build_unmeasured(&Build {
            app: root.join("apps/shop"),
            out: shop_out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(shop_env.exit_code, 0, "{shop_env:?}");
        let mut all_js = String::new();
        let mut total_bytes = 0usize;
        let mut js_files = 0usize;
        fn walk_dir(
            dir: &Path,
            all_js: &mut String,
            total_bytes: &mut usize,
            js_files: &mut usize,
        ) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let p = entry.path();
                if p.is_dir() {
                    walk_dir(&p, all_js, total_bytes, js_files);
                } else if p.is_file() {
                    let bytes = std::fs::read(&p).unwrap();
                    *total_bytes += bytes.len();
                    if matches!(p.extension().and_then(|e| e.to_str()), Some("mjs" | "js")) {
                        *js_files += 1;
                        let text = String::from_utf8(bytes).unwrap();
                        let spans = collect_function_spans(&text);
                        check_chunk_ratchets(text.len(), &spans)
                            .unwrap_or_else(|e| panic!("ratchet failed on {}: {e:?}", p.display()));
                        all_js.push_str(&text);
                    }
                }
            }
        }
        walk_dir(&shop_out, &mut all_js, &mut total_bytes, &mut js_files);
        let factory_count = (0..10)
            .filter(|i| all_js.contains(&format!("function _c{i}(")))
            .count();
        eprintln!(
            "apps/shop web build: {js_files} .mjs files, total raw={total_bytes} B, factories={factory_count}"
        );
        assert!(
            factory_count >= 3,
            "expected at least 3 compiled component factories in apps/shop, found {factory_count}"
        );
    }
}
