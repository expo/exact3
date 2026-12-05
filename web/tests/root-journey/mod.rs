use exact_engine_api::host_seams::web_runtime::{WebDom as Kernel, WebNodeRef as NodeRef};
use exact_engine_api::host_seams::web_runtime::{WebEvent as Event, WebRunner as Runner};
use exact_plan::Plan;
use exact_scene_schema::PropId;
use serde_json::{json, Value};

fn text(node: NodeRef<'_>) -> String {
    node.props.str(PropId::Text).unwrap_or("").to_string()
        + &node.child_nodes().map(text).collect::<String>()
}
pub fn observe(runner: &Runner<()>) -> Value {
    let mut values = serde_json::Map::new();
    for id in [
        "marketing-page",
        "docs-page",
        "counter-page",
        "product-detail",
        "product-missing",
        "form-page",
        "notfound-page",
    ] {
        values.insert(
            id.into(),
            json!(!runner.kernel().find_by_test_id(id).is_empty()),
        );
    }
    for id in [
        "counter-value",
        "product-list",
        "cart-badge",
        "cart-value",
        "form-error",
        "form-success",
        "live-count",
        "live-mark-state",
        "live-region",
    ] {
        let value = runner
            .kernel()
            .find_by_test_id(id)
            .into_iter()
            .next()
            .map(|key| text(runner.kernel().node_by_key(key).unwrap()));
        values.insert(id.into(), json!(value));
    }
    let head = runner.head();
    json!({"title":head.title,"description":head.description,"status":head.status.unwrap_or(200),"values":values})
}
pub fn frames(plan: Plan) -> Value {
    let mut runner =
        Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
    let mut frames = vec![];
    let mut current = "/".to_string();
    let mut top = runner.take_router_change().unwrap().top;
    for (op, arg) in [
        ("entry", "/"),
        ("navigate", "/docs"),
        ("navigate", "/counter"),
        ("press", "counter-increment"),
        ("press", "counter-increment"),
        ("navigate", "/products"),
        ("navigate", "/products?category=storage"),
        ("back", ""),
        ("forward", ""),
        ("navigate", "/products/fold-box?category=storage"),
        ("press", "cart-add"),
        ("press", "cart-add"),
        ("navigate", "/products?category=storage"),
        ("navigate", "/products?category=light"),
        ("navigate", "/products/paper-lamp?category=light"),
        ("press", "cart-add"),
        ("press", "cart-clear"),
        ("navigate", "/products/absent?category=storage"),
        ("navigate", "/form"),
        ("input", "invalid"),
        ("submit", ""),
        ("input", "valid@example.invalid"),
        ("submit", ""),
        ("navigate", "/live"),
        ("advance", "1000"),
        ("press", "live-mark"),
        ("advance", "3000"),
        ("navigate", "/docs"),
        ("advance", "9000"),
        ("navigate", "/live"),
        ("advance", "14000"),
        ("advance", "30000"),
        ("press", "live-mark"),
        ("navigate", "/counter"),
        ("navigate", "/missing"),
    ] {
        let root = runner.kernel().roots()[0];
        match op {
            "entry" => {}
            "navigate" => {
                runner.dispatch(root, Event::Navigate(arg.into())).unwrap();
            }
            "press" | "input" | "submit" => {
                let id = if op == "press" { arg } else { "reply-address" };
                let key = runner.kernel().find_by_test_id(id)[0];
                let node = runner.kernel().node_by_key(key).unwrap().id;
                runner
                    .dispatch(
                        node,
                        match op {
                            "press" => Event::Press,
                            "input" => Event::Input(arg.into()),
                            _ => Event::Submit,
                        },
                    )
                    .unwrap();
            }
            "advance" => {
                runner.advance(arg.parse().unwrap()).unwrap();
            }
            "back" => {
                assert!(
                    runner.host_back(top).unwrap().is_some(),
                    "the journey must take the runner's Back"
                );
            }
            "forward" => {
                assert!(
                    runner.host_forward(root).unwrap().is_some(),
                    "the journey must take the runner's Forward"
                );
            }
            _ => panic!("unsupported root checkpoint"),
        }
        if let Some(change) = runner.take_router_change() {
            top = change.top;
            current = change.url;
        }
        frames.push(json!({"op":op,"arg":arg,"url":current,"state":observe(&runner),"timer_due":runner.timer_due_ms()}));
    }
    assert_eq!(frames.len(), 35);
    assert_eq!(frames[30]["state"]["values"]["live-count"], "5 updates");
    assert_eq!(frames[31]["state"]["values"]["live-count"], "5 updates");
    json!(frames)
}
