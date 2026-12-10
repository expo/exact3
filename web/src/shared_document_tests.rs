//! Later documents of a shared publication: each is projected for its own route only when
//! the split replaces its activation, and its handler census counts its own records.
use crate::census::{Census, PublicationWork};
use crate::{build_for, drawing, Build, ColdEntries, Envelope};

/// Nine parameter shells share one URL module; `item` holds `body` beside its link to `about`.
fn shared(common: &str, body: &str) -> String {
    let extras: String = (0..8)
        .map(|i| format!("  extra{i} \"/extra{i}/:value{i}\" render=request\n"))
        .collect();
    format!(
        r#"routes nav
  home "/" render=build
  item "/items/:id" render=request
  about "/about" render=build
{extras}
component App
  state count = 0
  action increment
    count = count + 1
  action follow(url: string)
    nav = go(nav, url)
  view
    column navigationKey=top(nav).id.toString() navigate=follow
{common}      if top(nav).name == "home"
        link href=path("item", "one") testId="open"
          text "Open item"
      if top(nav).name == "item"
        text "Item" testId="item"
{body}        link href=path("about") testId="about-link"
          text "About"
      if top(nav).name == "about"
        text "About page marker" testId="about"
      text count.toString() testId="count"
"#
    )
}

fn publish(source: &str, cold: ColdEntries, work: PublicationWork) -> (Envelope, String) {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let out = temp.path().join("site");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Shared","app":{"id":"dev.exact.shared","name":"Shared"}}"#,
    )
    .unwrap();
    std::fs::write(app.join("app.contract"), source).unwrap();
    let mut census = Census::default();
    census.publication_work = std::rc::Rc::new(work);
    let build = Build {
        app,
        out: out.clone(),
        development: false,
        fragment: None,
    };
    let result = build_for(
        &build,
        None,
        cold,
        drawing::Transport::Worker,
        crate::Measure::ExactBrotli,
        &mut census,
    );
    let shell = std::fs::read_to_string(out.join("routes/1.html")).unwrap_or_default();
    (result, shell)
}

const BUTTON: &str = "      button press=increment testId=\"increment\"\n        text \"Add\"\n";

#[test]
fn a_shell_the_split_keeps_whole_keeps_every_route_view() {
    // Reading the stack needs the router, so the split keeps the item shell whole.
    let reads = "        text `${stack(nav).length}` testId=\"depth\"\n";
    let source = shared(BUTTON, reads);
    let (result, shell) = publish(&source, ColdEntries::CompareDeferred, Default::default());
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let regions = &result.result["regions"];
    assert!(regions["shared_url"].is_string(), "{regions}");
    assert!(regions["policies"].get("routes/1.html").is_none());
    assert!(regions["policies"].get("routes/3.html").is_some());
    assert!(
        shell.contains("About page marker"),
        "the kept shell lost about's view"
    );
    // Projected for its route alone, the kept shell would have no other route's view.
    let seed = PublicationWork {
        restrict_kept_documents: true,
        ..Default::default()
    };
    let (refused, _) = publish(&source, ColdEntries::CompareDeferred, seed);
    assert_eq!(refused.exit_code, 1);
    let message = format!("{:?}", refused.findings);
    assert!(
        message
            .contains("routes/1.html was projected for its route alone, but keeps its activation"),
        "{message}"
    );
    println!("seed refused: {message}");
}

#[test]
fn a_shared_document_counts_its_own_handlers() {
    let guarded = BUTTON
        .replace("      ", "        ")
        .replace("\"increment\"", "\"home-add\"");
    let common = format!("{BUTTON}      if top(nav).name == \"home\"\n{guarded}");
    let source = shared(&common, "");
    let (result, shell) = publish(&source, ColdEntries::Automatic, Default::default());
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let regions = &result.result["regions"];
    assert!(regions["shared_url"].is_string(), "{regions}");
    assert!(regions["policies"].get("routes/1.html").is_some());
    assert!(
        !shell.contains("home-add"),
        "the item shell carries home's button"
    );
    // The publication's records hold home's button, which the item shell does not emit
    // beside the common button and the navigate handler.
    let seed = PublicationWork {
        count_publication_handlers: true,
        ..Default::default()
    };
    let (refused, _) = publish(&source, ColdEntries::Automatic, seed);
    assert_eq!(refused.exit_code, 1);
    let message = format!("{:?}", refused.findings);
    assert!(
        message.contains("Handler census: 2 emitted, 3 recorded, 2 planned"),
        "{message}"
    );
    println!("seed refused: {message}");
}
