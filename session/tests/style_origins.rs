//! Every schema row uses the same development resolution path, including defaults.
use exact_core_engine::CoreEngine;
use exact_engine_api::Engine;
use exact_kernel_style::StyleId;
use exact_style::StyleRead;
use exact_style_api::{StyleOrigin, StyleTrace};

fn census(rows: &[StyleTrace], expected: usize) -> Result<(), String> {
    let count = rows.iter().filter(|r| r.len() == 1).count();
    eprintln!("style census: {count}/{expected}");
    if count != expected {
        return Err(format!(
            "{count}/{expected} style properties have an origin"
        ));
    }
    Ok(())
}
fn all() -> (Vec<StyleTrace>, usize) {
    let rows = StyleId::ALL;
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/style_origins/hello.contract");
    let (plan, map) = contract::compile_path_mapped(&path).unwrap();
    let table = map
        .development_table(&plan.encode(), path.parent().unwrap())
        .unwrap();
    let mut engine = CoreEngine::from_app(&path, 1).unwrap();
    engine.open("/").unwrap();
    let root = engine.scene()[0].node.unwrap();
    let trace = rows
        .iter()
        .map(|row| engine.style_trace_from(root, row.name(), &table).unwrap())
        .collect();
    (trace, rows.len())
}
#[test]
fn every_schema_style_has_a_resolution() {
    let (trace, count) = all();
    census(&trace, count).unwrap();
    assert!(trace
        .iter()
        .all(|r| matches!(r[0].origin, StyleOrigin::Default { .. })
            | matches!(r[0].origin, StyleOrigin::ComponentDefault { .. })));
}
#[test]
fn seeded_property_without_an_origin_is_refused() {
    let (mut trace, count) = all();
    trace[0].clear();
    assert_eq!(
        census(&trace, count),
        Err(format!(
            "{}/{count} style properties have an origin",
            count - 1
        ))
    );
}
#[test]
fn unknown_and_non_style_properties_are_refused_by_name() {
    let wrong = exact_style::style_property("text_colour").unwrap_err();
    assert!(wrong.contains("text_color"), "{wrong}");
    let wrong = exact_style::style_property("test_id").unwrap_err();
    assert!(wrong.contains("not a style"), "{wrong}");
}

#[test]
fn shared_alias_dial_and_default_origins_use_their_own_ranges() {
    use exact_engine_api::{Answered, Question};
    let app = std::env::temp_dir().join(format!("style-origins-{}", std::process::id()));
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("app.contract"),"style Shared\n  opacity=0.7\n\ncomponent App\n  view\n    column direction=\"rtl\"\n      text \"shared\" class=Shared color=\"ink\" testId=\"child\"\n      text \"default\" testId=\"plain\"\n").unwrap();
    std::fs::write(app.join("app.forma"),"forma origins\n\ndials\n  accent: color = #123456\n\ntheme\n  base = accent\n  ink = base\n").unwrap();
    {
        let mut engine = CoreEngine::from_app(&app.join("app.contract"), 1).unwrap();
        engine.open("/").unwrap();
        let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
            test_id: "child".into(),
        }) else {
            panic!("child is mounted")
        };
        let shared = engine.style_trace(node, "opacity").unwrap();
        let StyleOrigin::Shared {
            declaration,
            applying,
        } = &shared[0].origin
        else {
            panic!("{:?}", shared)
        };
        assert_eq!(declaration.line, 2);
        assert_eq!(applying.line, 7);
        let token = engine.style_trace(node, "text_color").unwrap();
        let StyleOrigin::Token { links, .. } = &token[0].origin else {
            panic!("{:?}", token)
        };
        assert_eq!(
            links.iter().map(|r| r.line).collect::<Vec<_>>(),
            vec![8, 7, 4]
        );
        assert_eq!(token[0].value, "#123456ff");
        let (plan, map) = contract::compile_path_mapped(&app.join("app.contract")).unwrap();
        let table = map.development_table(&plan.encode(), &app).unwrap();
        assert_eq!(
            engine.style_trace_from(node, "text_color", &table).unwrap(),
            token
        );

        let inherited = engine.style_trace(node, "direction").unwrap();
        let StyleOrigin::Inherited { node: ancestor, .. } = inherited[0].origin else {
            panic!("{:?}", inherited)
        };
        assert_eq!(inherited[1].node, ancestor);
        let default = engine.style_trace(node, "width").unwrap();
        assert!(matches!(default[0].origin, StyleOrigin::Default { .. }));
        std::fs::remove_file(app.join("app.contract")).unwrap();
        std::fs::remove_file(app.join("app.forma")).unwrap();
        assert_eq!(
            engine.style_trace_from(node, "text_color", &table).unwrap(),
            token
        );
    }
    std::fs::remove_dir_all(&app).unwrap();
}

#[test]
fn changed_source_cannot_relabel_the_running_plan() {
    let app = std::env::temp_dir().join(format!("style-stale-{}", std::process::id()));
    std::fs::create_dir_all(&app).unwrap();
    let source =
        |opacity| format!("component App\n  view\n    column opacity={opacity} testId=\"root\"\n");
    std::fs::write(app.join("app.contract"), source("0.7")).unwrap();
    let mut engine = CoreEngine::from_app(&app.join("app.contract"), 1).unwrap();
    engine.open("/").unwrap();
    let root = engine.scene()[0].node.unwrap();
    std::fs::write(app.join("app.contract"), source("0.6")).unwrap();
    let result = engine.style_trace(root, "opacity");
    std::fs::remove_dir_all(app).unwrap();
    assert!(result.is_err(), "stale map accepted: {result:?}");
    assert!(result.unwrap_err().contains("reopen"));
}
