//! End-to-end and W1 seeded-failure tests for LLP 1234 (static `data`) + LLP 1235
//! (data-driven static route prerendering, closed-domain parity, settled Markdown,
//! mixed-site 0-JS delivery, and `--previous` URL continuity).

use exact_static_web::{build, build_record::Recording, build_recorded, Build};
use std::fs;
use std::path::Path;

fn write(dir: &Path, rel: &str, body: &str) {
    let p = dir.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&p, body).unwrap();
}

#[test]
fn seeded_static_blog_data_pages_markdown_exact_path_zero_js() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    let out = tmp.path().join("out");

    write(
        &app,
        "app.json",
        r#"{
  "name": "Field Notes",
  "lang": "en",
  "web_host": "exact-path",
  "app": { "id": "dev.exact.fieldnotes", "name": "Field Notes" }
}"#,
    );
    write(
        &app,
        "articles.json",
        r###"[
  {
    "slug": "layout-solvers",
    "title": "Layout Solvers",
    "summary": "Deterministic layout across targets",
    "body": "## Solvers\n\nDeterministic **flex** and `grid` layout."
  },
  {
    "slug": "state-machines",
    "title": "State Machines",
    "summary": "Closed typed states",
    "body": "## States\n\nEvery transition is *explicit*."
  }
]"###,
    );
    write(
        &app,
        "app.contract",
        r#"type Article = {
  slug: string,
  title: string,
  summary: string,
  body: string,
}

data articles: Article[] from "./articles.json"

routes nav:
  home "/" render=build HomePage
  article "/articles/:slug" render=build pages=articles.map(a => a.slug) ArticlePage
  notfound render=build NotFoundPage

component App:
  view:
    column:
      outlet

component HomePage:
  view:
    main:
      head(title="Field Notes", description="Static blog")
      h1("Field Notes")
      for a in articles key=a.slug:
        link(href=path("article", a.slug)):
          text(a.title)

component ArticlePage(slug: string):
  derive article = articles.find(a => a.slug == slug)
  view:
    match article:
      some(a):
        article:
          head(title=a.title, description=a.summary)
          h1(a.title)
          text(a.body, markup="markdown")
          link(href=path("home")):
            text("Back home")
      none:
        h1("Not found")

component NotFoundPage:
  view:
    main:
      head(title="Missing")
      h1("Page missing")
"#,
    );

    let env = build(&Build {
        app: app.clone(),
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(env.exit_code, 0, "build failed: {:?}", env.findings);
    assert_eq!(
        env.result["enumerated_urls"],
        serde_json::json!(["/articles/layout-solvers", "/articles/state-machines"])
    );

    // Exact-path files exist with 0 <script> tags on every page.
    for rel in [
        "index.html",
        "articles/layout-solvers/index.html",
        "articles/state-machines/index.html",
        "404.html",
    ] {
        let html =
            fs::read_to_string(out.join(rel)).unwrap_or_else(|e| panic!("missing {rel}: {e}"));
        assert!(
            !html.contains("<script"),
            "{rel} must ship 0 B JS (no <script> tag):\n{html}"
        );
    }

    let home = fs::read_to_string(out.join("index.html")).unwrap();
    assert!(home.contains("href=\"/articles/layout-solvers\""));
    assert!(home.contains("href=\"/articles/state-machines\""));

    let solver = fs::read_to_string(out.join("articles/layout-solvers/index.html")).unwrap();
    assert!(solver.contains("<title>Layout Solvers</title>"));
    assert!(solver.contains("Deterministic layout across targets"));
    assert!(solver.contains("Solvers"));
    assert!(solver.contains("font-weight:700"));
    assert!(solver.contains("ui-monospace,monospace"));
    assert!(!solver.contains("**flex**"), "Markdown must be rendered");

    let machines = fs::read_to_string(out.join("articles/state-machines/index.html")).unwrap();
    assert!(machines.contains("<title>State Machines</title>"));
    assert!(machines.contains("font-style:italic"));

    // Editing `articles.json` changes `inputs_sha256` (cache invalidation seed).
    let hash1 = env.receipt.input["inputs_sha256"]
        .as_str()
        .unwrap()
        .to_string();
    write(
        &app,
        "articles.json",
        r###"[
  {
    "slug": "layout-solvers",
    "title": "Layout Solvers (Updated)",
    "summary": "Deterministic layout across targets",
    "body": "## Solvers\n\nUpdated body."
  },
  {
    "slug": "state-machines",
    "title": "State Machines",
    "summary": "Closed typed states",
    "body": "## States\n\nEvery transition is *explicit*."
  }
]"###,
    );
    let out2 = tmp.path().join("out2");
    let env2 = build(&Build {
        app: app.clone(),
        out: out2,
        development: false,
        fragment: None,
    });
    assert_eq!(env2.exit_code, 0, "{:?}", env2.findings);
    let hash2 = env2.receipt.input["inputs_sha256"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(hash1, hash2, "editing data JSON must change inputs_sha256");
}

#[test]
fn in_tree_static_blog_fixture_publishes_zero_js_exact_path_articles() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web-fixture/static-blog");
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("site");
    let env = build(&Build {
        app: fixture,
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(env.exit_code, 0, "fixture build failed: {:?}", env.findings);
    assert_eq!(
        env.result["enumerated_urls"],
        serde_json::json!(["/articles/layout-solvers", "/articles/state-machines"])
    );
    for rel in [
        "index.html",
        "articles/layout-solvers/index.html",
        "articles/state-machines/index.html",
        "404.html",
    ] {
        let html = fs::read_to_string(out.join(rel)).unwrap();
        assert!(!html.contains("<script"), "{rel} must ship 0 B JS");
    }
    let solver = fs::read_to_string(out.join("articles/layout-solvers/index.html")).unwrap();
    assert!(solver.contains("<title>Layout Solvers</title>"));
    assert!(solver.contains("font-weight:700"));
}

#[test]
fn seeded_previous_build_url_continuity_refuses_dropped_slug_until_redirect_added() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    let v1_out = tmp.path().join("v1");
    let v2_out = tmp.path().join("v2");
    let v3_out = tmp.path().join("v3");

    write(
        &app,
        "app.json",
        r#"{"name":"Docs","app":{"id":"dev.exact.docs","name":"Docs"}}"#,
    );
    write(&app, "slugs.json", r#"["intro", "guide"]"#);
    let base_contract = r#"data slugs: string[] from "./slugs.json"
routes nav:
  home "/" render=build
  doc "/docs/:slug" render=build pages=slugs
  notfound render=build
component App:
  view:
    column:
      text(top(nav).url)
"#;
    write(&app, "app.contract", base_contract);

    // 1. Build v1 with receipt recording (`enumerated_urls` stored in sidecar).
    let rec1 = Recording {
        toolchain: "test-toolchain-1",
        previous: None,
    };
    let res1 = build_recorded(
        &Build {
            app: app.clone(),
            out: v1_out.clone(),
            development: false,
            fragment: None,
        },
        Some(&rec1),
    );
    assert_eq!(res1.exit_code, 0, "v1 failed: {:?}", res1.findings);

    // 2. Remove `"intro"` from `slugs.json` without a redirect -> `--previous v1` MUST refuse!
    write(&app, "slugs.json", r#"["guide"]"#);
    let rec2 = Recording {
        toolchain: "test-toolchain-1",
        previous: Some(&v1_out),
    };
    let res2 = build_recorded(
        &Build {
            app: app.clone(),
            out: v2_out.clone(),
            development: false,
            fragment: None,
        },
        Some(&rec2),
    );
    assert_ne!(res2.exit_code, 0, "dropping URL without redirect must fail");
    assert!(
        res2.findings.iter().any(|f| f.id == "web.url-continuity"),
        "expected web.url-continuity finding, got: {:?}",
        res2.findings
    );
    assert!(!v2_out.exists(), "refused build must not publish out dir");

    // 3. Add `redirect "/docs/intro" -> home` -> `--previous v1` MUST pass!
    write(
        &app,
        "app.contract",
        r#"data slugs: string[] from "./slugs.json"
routes nav:
  home "/" render=build
  doc "/docs/:slug" render=build pages=slugs
  redirect "/docs/intro" -> home
  notfound render=build
component App:
  view:
    column:
      text(top(nav).url)
"#,
    );
    let res3 = build_recorded(
        &Build {
            app: app.clone(),
            out: v3_out.clone(),
            development: false,
            fragment: None,
        },
        Some(&rec2),
    );
    assert_eq!(
        res3.exit_code, 0,
        "redirected dropped URL should pass: {:?}",
        res3.findings
    );
    assert!(v3_out.join("docs/guide/index.html").exists());
}

#[test]
fn seeded_mixed_static_pages_and_interactive_counter_keeps_articles_zero_js() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    let out = tmp.path().join("out");

    write(
        &app,
        "app.json",
        r#"{"name":"Mixed","app":{"id":"dev.exact.mixed","name":"Mixed"}}"#,
    );
    write(
        &app,
        "articles.json",
        r#"[
  {"slug": "intro", "title": "Intro", "body": "Hello **world**"},
  {"slug": "guide", "title": "Guide", "body": "Read *more*"}
]"#,
    );
    write(
        &app,
        "app.contract",
        r#"type Article = {
  slug: string,
  title: string,
  body: string,
}
data articles: Article[] from "./articles.json"

routes nav:
  home "/" render=build
  article "/articles/:slug" render=build pages=articles.map(a => a.slug)
  counter "/counter" render=build
  notfound render=build

component App:
  state count = 0
  action inc:
    count = count + 1
  derive currentArticle = articles.find(a => a.slug == top(nav).params.slug)
  view:
    column:
      if top(nav).name == "home":
        h1("Home")
        link(href=path("article", "intro")):
          text("Read intro")
        link(href=path("counter")):
          text("Counter")
      elif top(nav).name == "article":
        match currentArticle:
          some(a):
            article:
              head(title=a.title)
              h1(a.title)
              text(a.body, markup="markdown")
          none:
            h1("Missing")
      elif top(nav).name == "counter":
        h1("Counter")
        text(`${count}`)
        button("Add", press=inc)
      else:
        h1("Not found")
"#,
    );

    let env = build(&Build {
        app,
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(env.exit_code, 0, "mixed build failed: {:?}", env.findings);

    // Home and enumerated articles ship 0 B JS!
    for rel in [
        "index.html",
        "articles/intro/index.html",
        "articles/guide/index.html",
    ] {
        let html = fs::read_to_string(out.join(rel)).unwrap();
        assert!(
            !html.contains("<script"),
            "static page {rel} in mixed app must have 0 <script> tags:\n{html}"
        );
    }

    // Counter stays interactive (has script).
    let counter = fs::read_to_string(out.join("counter/index.html")).unwrap();
    assert!(counter.contains("<script"), "counter must stay interactive");

    // `routes.json` omits wildcard `/articles/:slug` and includes concrete exact URLs!
    let routes_json: Vec<serde_json::Value> =
        serde_json::from_slice(&fs::read(out.join("routes.json")).unwrap()).unwrap();
    assert!(
        !routes_json
            .iter()
            .any(|r| r.get("pattern").and_then(|v| v.as_str()) == Some("/articles/:slug")),
        "routes.json must omit wildcard pattern for static pages route: {routes_json:?}"
    );
    assert!(
        routes_json
            .iter()
            .any(|r| r["url"] == "/articles/intro" && r["document"] == "articles/intro/index.html"),
        "routes.json must include concrete static page row: {routes_json:?}"
    );
}

#[test]
fn seeded_route_codec_closed_domain_matches_rust_including_empty_pages() {
    let source = r#"routes nav:
  home "/" render=build
  article "/articles/:slug" render=build pages=["intro", "guide"]
  empty "/empty/:slug" render=build pages=[]
  notfound render=build
component App:
  state count = 0
  action inc:
    count = count + 1
  view:
    column:
      text(top(nav).url)
      button("inc", press=inc)
"#;
    let compiled = contract::compile(source).expect("compile");
    let codec_js = {
        // Verify via a real build (both default split and unsplit ColdEntries::Full) that emits
        // the client route codec JS on a live app.
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("app");
        let out = tmp.path().join("out");
        write(
            &app,
            "app.json",
            r#"{"name":"Codec","app":{"id":"dev.exact.codec","name":"Codec"}}"#,
        );
        write(&app, "app.contract", source);
        let env = build(&Build {
            app: app.clone(),
            out: out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(env.exit_code, 0, "{:?}", env.findings);
        // Empty `pages=[]` emits zero `/empty/...` files; `/articles/intro` and `/articles/guide` exist.
        assert!(out.join("articles/intro/index.html").exists());
        assert!(out.join("articles/guide/index.html").exists());
        assert!(!out.join("empty").exists());
        // Extract the self-contained inline codec script via ColdEntries::Full so Bun evaluates
        // the exact emitted `routeRows`/`routeURL` block directly, while also asserting the
        // default split build carries the same closed-pages guard.
        if let Some(cont) = env.result["regions"]["continuation"].as_str() {
            let cont_js = fs::read_to_string(out.join(cont.trim_start_matches('/'))).unwrap();
            assert!(
                cont_js.contains("r.pages.includes(segments[i])"),
                "split runtime must enforce closed static pages"
            );
        }
        let full_out = tmp.path().join("full");
        let full_env = exact_static_web::build_with_cold_entries(
            &Build {
                app,
                out: full_out.clone(),
                development: false,
                fragment: None,
            },
            exact_static_web::ColdEntries::Full,
        );
        assert_eq!(full_env.exit_code, 0, "{:?}", full_env.findings);
        let html = fs::read_to_string(full_out.join("index.html")).unwrap();
        let start = html.rfind("<script>").expect("live route script") + "<script>".len();
        let end = html[start..].find("</script>").unwrap() + start;
        html[start..end].to_string()
    };

    // Extract the `routeURL` definitions from the emitted inline script and evaluate in bun.
    assert!(
        codec_js.contains(r#""pages":["intro","guide"]"#)
            && codec_js.contains(r#""pages":[]"#)
            && codec_js.contains("r.pages.includes(segments[i])"),
        "emitted JS codec must enforce closed static pages: {codec_js}"
    );
    let _ = compiled;

    let marker = "function routeURL(";
    let idx = codec_js.find("const {routeRows").expect("routeRows const");
    let fn_end = codec_js[idx..]
        .find("let nav;")
        .or_else(|| codec_js[idx..].find("function routeMove("))
        .unwrap_or(codec_js.len() - idx)
        + idx;
    assert!(codec_js[idx..fn_end].contains(marker));
    let snippet = &codec_js[idx..fn_end];
    let script = format!(
        r#"{snippet}
const cases = ["/articles/intro", "/articles/guide", "/articles/missing", "/empty/anything", "/"];
const out = cases.map(u => {{
  const d = routeURL(u, true);
  return [u, d.row.name];
}});
console.log(JSON.stringify(out));
"#
    );
    let run = std::process::Command::new("bun")
        .args(["-e", &script])
        .output()
        .expect("run bun closed-domain codec check");
    assert!(
        run.status.success(),
        "bun failed: {}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let rows: Vec<(String, String)> = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(
        rows,
        vec![
            ("/articles/intro".into(), "article".into()),
            ("/articles/guide".into(), "article".into()),
            ("/articles/missing".into(), "notfound".into()),
            ("/empty/anything".into(), "notfound".into()),
            ("/".into(), "home".into()),
        ]
    );
}

#[test]
fn static_publication_serves_interactive_pages_prerendered_routes() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    let out = tmp.path().join("dist");

    write(
        &app,
        "app.json",
        r#"{"name":"Recipes","lang":"en","app":{"id":"dev.exact.recipes","name":"Recipes"}}"#,
    );
    write(
        &app,
        "recipes.json",
        r#"[{"slug":"miso-ramen","title":"Miso Ramen"},{"slug":"overnight-oats","title":"Overnight Oats"}]"#,
    );
    write(
        &app,
        "app.contract",
        r#"type Recipe = { slug: string, title: string }
data recipes: Recipe[] from "./recipes.json"
routes nav:
  home "/" render=build
  recipe "/recipes/:slug" render=build pages=recipes.map(r => r.slug)
  notfound render=build

component App:
  state scale = 1
  action double:
    scale = scale * 2
  derive active = recipes.find(r => r.slug == top(nav).params.slug)
  view:
    column:
      if top(nav).name == "home":
        h1("Recipes")
        for r in recipes key=r.slug:
          link(href=path("recipe", r.slug)):
            text(r.title)
      elif top(nav).name == "recipe":
        match active:
          some(r):
            h1(r.title)
            text(`${scale}x`)
            button("Double", press=double)
          none:
            h1("Missing")
      else:
        h1("Not found")
"#,
    );

    let env = build(&Build {
        app,
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(env.exit_code, 0, "{:?}", env.findings);
    let envelope_path = tmp.path().join("dist.json");
    fs::write(&envelope_path, serde_json::to_string(&env).unwrap()).unwrap();

    let serve_mod = Path::new(env!("CARGO_MANIFEST_DIR")).join("serve/static-publication.mjs");
    let check = format!(
        r#"import {{ staticPublication }} from {mod_path};
const resolveRoute = staticPublication({dist});
const hit = await resolveRoute('/recipes/miso-ramen');
if (!hit || hit.status !== 200 || hit.found?.route !== '/recipes/miso-ramen/index.html') throw Error('expected 200 for /recipes/miso-ramen: ' + JSON.stringify(hit));
const miss = await resolveRoute('/recipes/nonexistent');
if (!miss || miss.status !== 404) throw Error('expected 404 for unknown slug: ' + JSON.stringify(miss));
"#,
        mod_path = serde_json::to_string(serve_mod.to_str().unwrap()).unwrap(),
        dist = serde_json::to_string(out.to_str().unwrap()).unwrap(),
    );
    let run = std::process::Command::new("bun")
        .args(["-e", &check])
        .output()
        .expect("run bun staticPublication check");
    assert!(
        run.status.success(),
        "staticPublication failed on interactive pages= publication:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn bare_hr_emits_layout_default_rule_and_tabpanel_covering_css_is_scoped() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    let out = tmp.path().join("dist");
    write(
        &app,
        "app.json",
        r#"{"name":"HrTest","lang":"en","app":{"id":"dev.exact.hr","name":"HrTest"}}"#,
    );
    write(
        &app,
        "app.contract",
        r#"routes nav:
  home "/" render=build

component App:
  view:
    column:
      text("Above")
      hr
      text("Below")
"#,
    );
    let env = build(&Build {
        app,
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(env.exit_code, 0, "{:?}", env.findings);
    let html = fs::read_to_string(out.join("index.html")).unwrap();
    assert!(
        html.contains("data-exact-layout=\"r\"")
            && html.contains(":where([data-exact-layout=r]){width:100%}"),
        "bare <hr> must emit LayoutDefaults rule r: {html}"
    );
    assert!(
        !html.contains("[role=tabpanel]:has"),
        "non-tabpanel page must pay 0 B for tabpanel covering CSS"
    );

    // Tabpanel app gets the pointer-events:none covering CSS rule.
    let tab_app = tmp.path().join("tabs");
    let tab_out = tmp.path().join("tabs-dist");
    write(
        &tab_app,
        "app.json",
        r#"{"name":"Tabs","lang":"en","app":{"id":"dev.exact.tabs","name":"Tabs"}}"#,
    );
    write(
        &tab_app,
        "app.contract",
        r#"routes nav:
  tab first "/"
  tab second "/second"

component App:
  action pick(t: string):
    nav = select(nav, t)
  view:
    column position="relative" height=300:
      row role="tablist":
        button role="tab" aria-controls="panel-first" aria-selected=(nav.tab == "first") press=pick("first"):
          text("First")
        button role="tab" aria-controls="panel-second" aria-selected=(nav.tab == "second") press=pick("second"):
          text("Second")
      for tab in nav.tabs key=tab.name:
        column role="tabpanel" id=`panel-${tab.name}` position="absolute" inset=0:
          for entry in tab.stack key=entry.id:
            column navigationKey=`${entry.id}`:
              text(entry.name)
"#,
    );
    let tab_env = build(&Build {
        app: tab_app,
        out: tab_out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(tab_env.exit_code, 0, "{:?}", tab_env.findings);
    let tab_html = fs::read_to_string(tab_out.join("index.html")).unwrap();
    assert!(
        tab_html.contains("[role=tabpanel]:has(>[data-route-pane][inert])"),
        "tabpanel page must emit inactive tabpanel pointer-events:none covering CSS: {tab_html}"
    );
}
