use exact_plan::{asm::Asm, Code, EventKind, Opcode, Stdlib};
use std::{fs, process::Command};

const APP: &str = r#"
routes nav
  home "/" render=build
    item "/items/:id" render=request
    other "/other" render=request
    later "/later" render=request
EXTRA
component App
  state count = 0
  state target = "/later"
  action firstRoute(url: string)
    nav = go(nav, "/other")
  action secondRoute
    nav = go(nav, target)
    count = count + 1
  action increment
    count = count + 1
  view
    main navigationKey=`${top(nav).id}` navigate=firstRoute
      if top(nav).name == "home"
        link href=path("item", "one") testId="open"
          text "Open item"
      if top(nav).name == "item"
        text "Item" testId="item"
      if top(nav).name == "other"
        column
          button press=secondRoute
            text "Secondary action"
          text "Other" testId="other"
          link href="/items/one" testId="next"
            text "Next"
      if top(nav).name == "later"
        text "Later" testId="later"
      button press=increment testId="increment"
        text count.toString() testId="count"
"#;

#[test]
#[ignore = "runs both publications in Chromium"]
fn typed_navigate_handlers_publish_the_selected_route() {
    let temporary = tempfile::tempdir().unwrap();
    let app = temporary.path().canonicalize().unwrap();
    let entry = app.join("app.contract");
    fs::write(
        app.join("app.json"),
        include_str!("../tests/route-loading/app.json"),
    )
    .unwrap();
    for count in [4, 32] {
        let extra = (4..count)
            .map(|i| format!("    unused{i} \"/unused/{i}\" render=request\n"))
            .collect::<String>();
        for development in [true, false] {
            for shape in ["destination", "filter", "destination-seed", "filter-seed"] {
                let seeded = shape.ends_with("-seed");
                if seeded && (count != 4 || development) {
                    continue;
                }
                let source = APP.replace("EXTRA", &extra);
                let source = if shape == "destination-seed" {
                    source.replace("nav = go(nav, target)", "nav = go(nav, \"/items/one\")")
                } else {
                    source
                };
                fs::write(&entry, source).unwrap();
                let mut checked =
                    contract::compile_path_mapped_with_omissions(&entry, development).unwrap();
                let plan = &mut checked.0;
                // Navigation roots and callback expressions are restricted in source.
                // Exercise the corresponding handler and action records at the plan boundary.
                let second = plan
                    .handlers
                    .iter()
                    .position(|h| {
                        let action = plan.action(h.action);
                        plan.str(action.name) == "secondRoute"
                    })
                    .unwrap();
                let owner = plan
                    .nodes
                    .iter()
                    .position(|n| n.handlers.iter().any(|h| h.0 as usize == second))
                    .unwrap();
                let parent = exact_plan::PlanView::new(&plan)
                    .node_parent(exact_plan::NodesId(owner as u32))
                    .unwrap()
                    .0 as usize;
                let nodes = plan.nodes.to_mut();
                assert_eq!(nodes[parent].handlers.len, 0);
                nodes[parent].handlers = std::mem::take(&mut nodes[owner].handlers);
                plan.handlers[second].event = EventKind::Navigate;
                if shape.starts_with("filter") {
                    let id = plan
                        .handlers
                        .iter()
                        .find(|h| plan.str(plan.action(h.action).name) == "firstRoute")
                        .unwrap()
                        .action;
                    let target = plan
                        .slots
                        .iter()
                        .position(|s| plan.str(s.name) == "target")
                        .unwrap();
                    let mut asm = Asm::new();
                    let end = asm.label();
                    if seeded {
                        asm.load_param(0);
                    } else {
                        asm.load_slot(exact_plan::SlotsId(target as u32));
                    }
                    asm.list(1)
                        .each_item(Opcode::Filter, end)
                        .load_slot(plan.router.unwrap())
                        .load_local(0)
                        .call(Stdlib::Go)
                        .store_slot(plan.router.unwrap())
                        .bool(true)
                        .place(end)
                        .simple(Opcode::Pop);
                    let bytes = asm.finish();
                    plan.actions[id.0 as usize].body = Code {
                        offset: plan.code.len() as u32,
                        len: bytes.len() as u32,
                    };
                    plan.code.to_mut().extend(bytes);
                }
                let out = app.join(format!("{shape}-{count}-{development}"));
                let site = crate::prepare_for_with_overlays(
                    &contract::CompileOverlays::default(),
                    &crate::Build {
                        app: app.clone(),
                        out: out.clone(),
                        development,
                        fragment: None,
                    },
                    &mut crate::census::Census::default(),
                    None,
                    crate::ColdEntries::CompareDeferred,
                    crate::drawing::Transport::Worker,
                    Some(&checked),
                )
                .unwrap_or_else(|findings| panic!("{shape}: {findings:?}"));
                if !development {
                    assert!(
                        site.regions.is_some(),
                        "{shape} must exercise deferred transfer"
                    );
                }
                for (name, bytes) in site.files {
                    let path = out.join(name);
                    fs::create_dir_all(path.parent().unwrap()).unwrap();
                    fs::write(path, bytes).unwrap();
                }
                fs::write(
                    out.join("regions.json"),
                    site.regions.unwrap_or_default().to_string(),
                )
                .unwrap();
            }
        }
    }
    let output = Command::new("bun")
        .args(["tests/route-handler-shapes.mjs", app.to_str().unwrap()])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    print!("{}", String::from_utf8_lossy(&output.stdout));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
