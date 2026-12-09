use super::*;
use std::{env, fs};

#[test]
fn literal_scalar_stages_two_string_writes_and_names_the_direct_lowering_refusal() {
    let source = r#"routes nav
  home "/" render=build
    item "/b" render=build
component App
  state first = ""
  state second = ""
  action writeBoth
    first = "A"
    second = "B"
  view
    column
      if top(nav).name == "home"
        button press=writeBoth
          text first
        text second
        link href=path("item")
          text "Item"
      if top(nav).name == "item"
        text "Item"
"#;
    let compiled = contract::compile(source).unwrap();
    let runner = projection::boot(compiled.clone(), "/").unwrap();
    let plan = Plan::new(&compiled);
    assert_eq!(
        script(&plan, &runner, false, None, false, false).unwrap_err(),
        "Cannot lower action writeBoth (resource action has several writes)"
    );
    let script = script(&plan, &runner, false, None, true, false)
        .unwrap()
        .unwrap();
    assert!(script.contains(r#"write(0,"A");write(1,"B");"#));
}

#[test]
fn publish_a_cold_scalar_bounded_list() {
    let source = r#"routes nav
  home "/" render=build
  detail "/detail" render=request
  notfound
component App
  state draft = "a,b"
  state excess = "a,b,c"
  state tags: string[2] = ["initial"]
  action save
    tags = draft.split(",")
  action refuse
    tags = excess.split(",")
  view
    column
      text tags.join(",") testId="tags"
      button press=save testId="save"
        text "Save"
      button press=refuse testId="refuse"
        text "Refuse"
"#;

    let compiled = contract::compile(source).unwrap();
    let plan = Plan::new(&compiled);
    let runner = projection::boot(compiled.clone(), "/").unwrap();
    // The publisher currently defers only literal scalar slots. Drive its
    // scalar renderer directly to check the selection it makes when called.
    assert!(!crate::regions::eligible(&plan));
    let script = script(&plan, &runner, false, None, false, false)
        .unwrap()
        .unwrap();
    assert!(plan.facts.list_maximum.get());
    let Some(output) = env::var_os("EXACT_COLD_SCALAR_LIST") else {
        return;
    };
    let site = |test_id| {
        let key = runner.kernel().find_by_test_id(test_id)[0];
        runner
            .view_site(runner.kernel().node_by_key(key).unwrap().id)
            .unwrap()
            .0
    };
    fs::write(
        output,
        format!(
            "<main><p data-k=n{} data-testid=tags>initial</p><button data-k=n{} data-testid=save>Save</button><button data-k=n{} data-testid=refuse>Refuse</button><script>(()=>{{const r=document.currentScript.parentElement,regionState={{slots:[]}};{script}}})();</script></main>",
            site("tags"), site("save"), site("refuse")
        ),
    )
    .unwrap();
}

#[test]
fn scalar_script_falls_back_when_non_href_or_region_reads_url() {
    let source = r#"routes nav
  home "/" render=build
    detail "/detail" render=request
component App
  state count = 0
  action inc
    count = count + 1
  action follow(url: string)
    nav = go(nav, url)
  view
    main navigationKey=`${top(nav).id}` navigate=follow
      if top(nav).name == "home"
        button press=inc
          text `${count}`
        text searchParam(top(nav), "q")
        link href="/detail"
          text "Detail"
      else
        text "Detail"
"#;
    let compiled = contract::compile(source).unwrap();
    let plan = Plan::new(&compiled);
    let runner = projection::boot(compiled.clone(), "/").unwrap();
    assert!(script(&plan, &runner, false, None, false, false)
        .unwrap()
        .is_none());
}
