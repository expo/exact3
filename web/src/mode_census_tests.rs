use crate::{
    expr::{self, Scope},
    plan::Plan,
    projection::styles,
};
use exact_kernel::{style::theme, StyleId, StyleProps};
use exact_plan::{BindingKind, Opcode, StrId, Value};
use exact_runner::{bridge, vm};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

fn paths(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            if !matches!(
                path.file_name().unwrap().to_str().unwrap(),
                "target" | "node_modules" | ".git"
            ) {
                paths(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "contract") {
            out.push(path);
        }
    }
}

#[test]
fn mode_binding_shape_census() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let temp = tempfile::tempdir().unwrap();
    for extension in ["contract", "forma"] {
        std::fs::copy(
            root.join(format!("session/tests/style_origins/selection.{extension}")),
            temp.path().join(format!("app.{extension}")),
        )
        .unwrap();
    }
    let mut corpus = vec![];
    paths(&root.join("contract/corpus"), &mut corpus);
    let mut fixtures = vec![temp.path().join("app.contract")];
    for dir in ["apps", "web/tests", "session/tests"] {
        paths(&root.join(dir), &mut fixtures);
    }
    for (group, paths) in [("corpus", corpus), ("fixtures", fixtures)] {
        let (
            mut accepted,
            mut bindings,
            mut varying,
            mut shape,
            mut unequal,
            mut fallback,
            mut omitted,
            mut pins,
        ) = (0, 0, 0, 0, 0, 0, 0, 0);
        for path in &paths {
            // An origin collection source is read as its ported envelope's plan.
            let (raw, map) = match contract::compile_path_mapped_with_omissions(path, true) {
                Ok(compiled) => compiled,
                Err(errors) if errors.iter().any(|e| e.id == "lower-collection-port") => {
                    match contract::compile_path_ported(path) {
                        Ok(contract::PortCompiled::Collection(app)) => {
                            (app.plan.plan().clone(), app.map)
                        }
                        other => panic!("{}: {:?}", path.display(), other.map(|_| "ordinary")),
                    }
                }
                Err(_) => continue,
            };
            accepted += 1;
            omitted += map.omitted_style_record_count();
            if raw.theme.is_empty() {
                continue;
            }
            bridge::role_overrides(&raw);
            let plan = Plan::new(&raw);
            let n = bridge::tuples(&plan);
            for (i, node) in plan.nodes.iter().enumerate() {
                let nid = exact_plan::NodesId(i as u32);
                let mut scope = plan
                    .node_arm(nid)
                    .map_or_else(Scope::default, |arm| Scope::at_arm(&plan, arm));
                scope.turns = true;
                for b in node.bindings.iter().map(|id| plan.binding(id)) {
                    if b.kind != BindingKind::Style {
                        continue;
                    }
                    if b.id == StyleId::Mode as u16 {
                        pins += 1;
                        continue;
                    }
                    let mut leaves = Vec::new();
                    if expr::finite(&plan, b.expr, &scope, &mut |v| {
                        leaves.push(v.clone());
                        Ok(String::new())
                    })
                    .is_err()
                    {
                        leaves.clear();
                        leaves.extend(
                            vm::instructions(plan.code(b.expr))
                                .map(Result::unwrap)
                                .filter(|ins| ins.op == Opcode::Str)
                                .map(|ins| Value::str(plan.str(StrId(ins.args[0] as u32)))),
                        );
                        fallback += 1;
                    }
                    let mut reads = false;
                    let mut changes = false;
                    let mut changes_shape = false;
                    for value in leaves {
                        let mut results = BTreeSet::new();
                        let mut shapes = BTreeSet::new();
                        let mut examples = Vec::new();
                        for tuple in 0..n {
                            let before = bridge::set_tuple(tuple);
                            let mut style = StyleProps::default();
                            let (printed, names) = theme::recorded(|| {
                                let id = if bridge::unsets(b.id, &value) {
                                    StyleId::from_bit(b.id as u32).unwrap()
                                } else {
                                    bridge::set_binding_style(&mut style, &b, &value, &plan)
                                        .map_err(|e| format!("{e:?}"))?
                                };
                                styles::declaration(&style, id, &plan)
                            });
                            bridge::set_tuple(before);
                            reads |= !names.is_empty();
                            let keys = printed.as_ref().map(|s| {
                                s.split(';')
                                    .filter_map(|d| d.split_once(':').map(|(k, _)| k))
                                    .collect::<Vec<_>>()
                            });
                            let classification = format!(
                                "{keys:?} paired={} root={}",
                                styles::paired_shadow(&style),
                                plan.node_parent(nid).is_none() && styles::root_value(&style)
                            );
                            shapes.insert(classification.clone());
                            results.insert(format!("{printed:?}"));
                            examples.push((printed, classification, names));
                        }
                        if examples.iter().all(|(_, _, names)| names.is_empty()) {
                            continue;
                        }
                        changes |= results.len() > 1;
                        changes_shape |= shapes.len() > 1;
                        if shapes.len() > 1 {
                            println!(
                                "SHAPE {} node {i} {} {value:?}: {examples:?}",
                                path.file_name().unwrap().to_string_lossy(),
                                StyleId::from_bit(b.id as u32).unwrap().name()
                            );
                        }
                    }
                    bindings += usize::from(reads);
                    varying += usize::from(reads && n > 1);
                    shape += usize::from(changes_shape);
                    unequal += usize::from(changes);
                }
            }
        }
        println!("SHAPE {group}: accepted={accepted}/{} reads={bindings} reads_with_axes={varying} different_values={unequal} different_shapes={shape} omitted={omitted} pins={pins} nonfinite_checked_literals={fallback}", paths.len());
        assert!(accepted >= if group == "corpus" { 60 } else { 130 });
        if group == "fixtures" {
            assert!(bindings >= 8 && unequal >= 2);
        }
        assert!(
            shape * 20 <= unequal,
            "tuple-dependent declaration shapes exceed the adoption threshold"
        );
    }
}

#[test]
fn mode_sheet_and_viewport_use_the_same_patch_loop() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mode-viewport");
    let mut failures = vec![];
    for development in [false, true] {
        let (compiled, map) = contract::compile_path_mapped(&app.join("app.contract")).unwrap();
        let runner = crate::projection::boot(compiled, "/").unwrap();
        let mut census = crate::census::Census::default();
        census.development = development;
        census.fragment = Some("guest-app".into());
        let page =
            crate::projection::project(&runner, &map, &app, &[], &mut census, true, false).unwrap();
        assert!(!census.mode_css.is_empty() && page.viewport_reads.is_some());
        if !census.refusals.is_empty() {
            failures.push((development, census.refusals));
        } else {
            assert!(page.html.contains("if(n!==modeSheet)"));
            assert_eq!(page.html.contains("$work.domScans++"), development);
            if let Some(out) = std::env::var_os("EXACT_MODE_PINS_OUT") {
                let dir = PathBuf::from(out).join(format!("mode-viewport-{development}"));
                std::fs::create_dir_all(&dir).unwrap();
                let css = census.mode_css.values().cloned().collect::<String>();
                std::fs::write(dir.join("index.html"), format!(
                    r#"<!doctype html><section id="guest-app"><style data-exact-mode-sheet>@scope (#guest-app){{{css}}}</style>{}</section>"#,
                    page.html
                )).unwrap();
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}
