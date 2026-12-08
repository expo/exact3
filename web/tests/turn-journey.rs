use std::path::{Path, PathBuf};

#[test]
fn journey_publications() {
    publish("turn-journey", "EXACT_JOURNEY_OUTPUT");
}

#[test]
fn delivery_publications() {
    publish("delivery-turn", "EXACT_DELIVERY_OUTPUT");
}

#[test]
fn delivery_startup_publications() {
    let output = "EXACT_DELIVERY_STARTUP_OUTPUT";
    publish("delivery-turn/startup", output);

    let source = include_str!("../../apps/web-fixture/delivery-turn/startup/app.contract");
    let component = "component App:\n";
    let shell = "      text(\"{range(marks).length}\", testId=\"marked\")";
    let loaded = "load loaded: Catalogue = inventory() when atCatalogue";
    let other = "      link(href=\"/other\", testId=\"away\"):";
    let keyed = edit(source, &[
        (component, concat!(
            "source supplement(id: string) -> Catalogue:\n",
            "  url \"https://delivery.example/supplement/{id}\"\n\ncomponent App:\n",
            "  state supplements = [\"one\", \"two\", \"three\", \"four\", \"five\", \"six\", \"seven\"]\n",
            "  load added: Catalogue = supplement(id) for id in supplements\n",
        )),
        (shell, &format!("{shell}\n      text(\"/*resource.gates.end*/\", testId=\"authored-marker\")")),
    ]);
    let pending = edit(source, &[(shell, &format!(
        "{shell}\n      text(\"{{(loaded.pending || incoming.pending) ? \\\"Pending\\\" : \\\"Settled\\\"}} {{marks}}\", testId=\"load-state\")",
    ))]);
    let gate = edit(&pending, &[
        ("  rows: Row[],", "  rows: Row[],\n  ok: bool,"),
        (loaded,
            "load blocker: Catalogue = arrival(\"blocker\") when marks > 0 else empty()\n  load loaded: Catalogue = inventory() when atCatalogue && !blocker.failed"),
        (shell, &format!(
            "{shell}\n      text(blocker.failed ? \"Failed\" : \"Open\", testId=\"gate-state\")",
        )),
        ("              column(testId=\"collection\"):", concat!(
            "              column(testId=\"collection\"):\n",
            "                text(\"{range(blocker.rows.length > 0 ? -1 : 0).length}\")",
        )),
    ]);
    let first_panel = "            if visit.name == \"other\" && marks != 0:\n";
    assert_eq!(gate.matches(first_panel).count(), 1);
    let gate_small = gate.split_once(first_panel).unwrap().0.to_owned();
    let replace = edit(&pending, &[(other, &format!(
        "      link(href=\"/arrivals/8\", testId=\"replace-request\"):\n        text(\"New arrival\")\n{other}",
    ))]);
    let referrer = edit(
        &pending,
        &[(loaded, "load loaded: Catalogue = inventory()")],
    );
    let never = edit(
        &pending,
        &[(loaded, "load loaded: Catalogue = inventory() when false")],
    );
    let arguments = edit(&pending, &[
        ("source inventory()", "source inventory(id: string)"),
        ("delivery.example/inventory", "delivery.example/inventory/{id}"),
        (loaded, "load loaded: Catalogue = inventory(marks == 0 ? \"original\" : \"replacement\") when atCatalogue"),
    ]);
    // The seed: the same page, its gate one the launch set cannot read, so it keeps none.
    let unread = edit(
        &arguments,
        &[("when atCatalogue", "when atCatalogue && marks >= 0")],
    );
    let mutation = edit(
        &pending,
        &[
            (
                component,
                concat!(
                    "source update() -> Catalogue:\n",
                    "  url \"https://delivery.example/update\"\n",
                    "  method \"POST\"\n\ncomponent App:\n",
                ),
            ),
            (
                "  def mark:",
                concat!(
                    "  send saved: Catalogue refreshes loaded\n",
                    "  def save:\n",
                    "    start saved = update()\n",
                    "  def mark:",
                ),
            ),
            (
                other,
                &format!(
                    "      button(press=save, testId=\"save\"):\n        text(\"Save\")\n{other}"
                ),
            ),
        ],
    );
    let input_view = concat!(
        "      input(keydown=remember, testId=\"key\", aria-label=\"Key\")\n",
        "      text(lastKey, testId=\"last-key\")\n",
        "      text(\"{elapsed}\", testId=\"elapsed\")\n",
        "      row(role=\"tablist\"):\n",
        "        button(role=\"tab\", press=mark, testId=\"tab-first\"):\n",
        "          text(\"First\")\n",
        "        button(role=\"tab\", press=mark, testId=\"tab-second\"):\n",
        "          text(\"Second\")\n",
        "      scroll(height=64, width=\"100%\", overflow-y=\"auto\", testId=\"scroller\"):\n",
        "        box(height=480, flex-shrink=0)\n",
        "      text(\"startupBoundary(activate)\", testId=\"authored-marker\")\n",
    );
    let inputs = edit(
        &pending,
        &[
            (
                "  def mark:",
                concat!(
                    "  state lastKey = \"none\"\n",
                    "  state elapsed = 0\n",
                    "  def remember(value: string):\n",
                    "    lastKey = value\n",
                    "  def sample:\n",
                    "    elapsed = performanceNow()\n",
                    "  task once mount:\n",
                    "    after(300, sample)\n",
                    "  def mark:",
                ),
            ),
            (other, &format!("{input_view}{other}")),
        ],
    );
    let gap = edit(
        &inputs,
        &[
            (
                "    arrival \"/arrivals/:id\" render=request",
                concat!(
                    "    middle \"/middle\":\n",
                    "      end \"/end\"\n",
                    "    arrival \"/arrivals/:id\" render=request",
                ),
            ),
            (
                "  state lastKey",
                concat!(
                    "  derive first = searchParam(nav.current, \"a\")\n",
                    "  derive second = searchParam(nav.current, \"b\")\n",
                    "  state draft = \"initial\"\n",
                    "  state restores = 0\n",
                    "  def restore(value: string):\n",
                    "    draft = value\n",
                    "    restores = restores + 1\n",
                    "  def pushMiddle:\n",
                    "    nav = push(nav, \"/middle\")\n",
                    "  def pushEnd:\n",
                    "    nav = push(nav, \"/end\")\n",
                    "  def pop:\n",
                    "    nav = back(nav)\n",
                    "  state lastKey",
                ),
            ),
            (
                concat!(
                    "      link(href=\"/other\", testId=\"away\"):\n",
                    "        text(\"Other\")"
                ),
                concat!(
                    "      text(\"{first}|{second}\", testId=\"query\")\n",
                    "      text(nav.current.url, testId=\"route-url\")\n",
                    "      text(\"{restores}\", testId=\"restores\")\n",
                    "      for label in [\"draft\"] key=label:\n",
                    "        input(value=draft, input=restore, testId=label, aria-label=\"Draft\")\n",
                    "        input(input=restore, testId=\"kept-input\", aria-label=\"Kept input\")\n",
                    "      button(press=pushMiddle, testId=\"middle\"):\n",
                    "        text(\"Middle\")\n",
                    "      button(press=pushEnd, testId=\"end\"):\n",
                    "        text(\"End\")\n",
                    "      button(press=pop, testId=\"back\"):\n",
                    "        text(\"Back\")\n",
                    "      link(href=\"/other\", testId=\"away\"):\n",
                    "        text(\"Other\")\n",
                    "      box(height=900, flex-shrink=0)\n",
                    "      text(\"Fragment target\", id=\"target\")\n",
                    "      box(height=900, flex-shrink=0)",
                ),
            ),
            (
                "            if visit.name == \"other\":\n",
                concat!(
                    "            if visit.name == \"middle\":\n",
                    "              Draft()\n",
                    "            if visit.name == \"other\":\n",
                ),
            ),
        ],
    ) + concat!(
        "\ncomponent Draft:\n",
        "  state kept = 0\n",
        "  def remember:\n",
        "    kept = kept + 1\n",
        "  view:\n",
        "    column:\n",
        "      button(press=remember, testId=\"keep\"):\n",
        "        text(\"Keep\")\n",
        "      text(\"{kept}\", testId=\"kept\")\n",
    );
    let restored_control = edit(
        &gap,
        &[(
            "      for label in [\"draft\"] key=label:\n",
            concat!(
                "      input(type=\"checkbox\", checked=restores > 0, testId=\"restore-check\", aria-label=\"Restored draft\")\n",
                "      for label in [\"draft\"] key=label:\n",
            ),
        )],
    );
    let scroller = concat!(
        "      scroll(height=64, width=\"100%\", overflow-y=\"auto\", testId=\"scroller\"):\n",
        "        box(height=480, flex-shrink=0)\n",
    );
    let first_capture_ordinary = edit(
        &gap,
        &[
            (
                "              Draft()\n",
                "              text(\"Middle\")\n",
            ),
            ("  task once mount:\n    after(300, sample)\n", ""),
        ],
    );
    let first_capture = edit(
        &first_capture_ordinary,
        &[(
            "input(value=draft, input=restore",
            "input(type=\"password\", value=draft, input=restore",
        )],
    );
    let first_capture_window = edit(&first_capture, &[(scroller, "")]);
    let first_capture_kept = edit(
        &first_capture_ordinary,
        &[(
            "              column(testId=\"collection\"):",
            "              if visit.name == \"catalogue\":\n                Draft()\n              column(testId=\"collection\"):",
        )],
    );
    let scrollers = |count| {
        edit(&gap, &[(scroller, &format!(concat!(
            "      for i in range({}) key=i:\n",
            "        scroll(height=64, width=\"100%\", overflow-y=\"auto\", testId=\"count-scroll-{{i}}\"):\n",
            "          box(height=480, flex-shrink=0)\n",
        ), count))])
    };
    for (name, source) in [
        ("keyed", keyed),
        ("pending", pending),
        ("gate", gate),
        ("gate-small", gate_small),
        ("replace", replace),
        ("arguments", arguments),
        ("arguments-unread", unread),
        ("never", never),
        ("mutation", mutation),
        ("referrer", referrer),
        ("inputs", inputs),
        ("scrollers-8", scrollers(8)),
        ("scrollers-64", scrollers(64)),
        ("gap", gap),
        ("first-capture", first_capture),
        ("first-capture-ordinary", first_capture_ordinary),
        ("first-capture-window", first_capture_window),
        ("first-capture-kept", first_capture_kept),
        ("restored-control", restored_control),
    ] {
        let app = tempfile::tempdir().unwrap();
        std::fs::write(app.path().join("app.contract"), source).unwrap();
        std::fs::write(
            app.path().join("app.json"),
            include_str!("../../apps/web-fixture/delivery-turn/startup/app.json"),
        )
        .unwrap();
        let kept = tempfile::tempdir().unwrap();
        let out = std::env::var_os(output).map(|dir| PathBuf::from(dir).join(name));
        let out = out.unwrap_or_else(|| kept.path().into());
        publish_to(app.path(), Some(out.clone()));
        match name {
            "arguments" => read_at_catalogue(&out).unwrap(),
            "arguments-unread" => assert!(read_at_catalogue(&out).is_err(), "the seed"),
            "never" => read_at_start(&out, [false; 3]).unwrap(),
            _ => {}
        }
    }
}

/// `arguments` asks `loaded` (refused for its argument, which reads state) only at the
/// catalogue: its gate, kept by the launch set, is false elsewhere, so a large page there
/// does not wait for it at start, and publishes no startup boundary (`routeOpen`).
fn read_at_catalogue(out: &Path) -> Result<(), String> {
    read_at_start(out, [true, false, false])
}

/// `never` asks `loaded` on no page (`when false`, the set's refusal keeping that gate), so
/// no page of it waits for a read at start.
fn read_at_start(out: &Path, startup: [bool; 3]) -> Result<(), String> {
    let pages = ["index.html", "other/index.html", "404.html"]
        .into_iter()
        .zip(startup);
    for mode in ["release", "development"] {
        for (page, startup) in pages.clone() {
            let html = std::fs::read_to_string(out.join(mode).join(page)).unwrap();
            if html.contains("function routeOpen(") != startup {
                return Err(format!("{mode}/{page}: startup boundary {}", !startup));
            }
        }
    }
    Ok(())
}

fn edit(source: &str, changes: &[(&str, &str)]) -> String {
    changes
        .iter()
        .fold(source.to_owned(), |source, (anchor, replacement)| {
            assert_eq!(source.matches(anchor).count(), 1, "{anchor}");
            source.replacen(anchor, replacement, 1)
        })
}

#[test]
fn delivery_mount_publications() {
    publish("delivery-mount", "EXACT_DELIVERY_MOUNT_OUTPUT");
}

#[test]
fn delivery_mount_split_publications() {
    let source = tabless_mount();
    delivery_variant(&source, "EXACT_DELIVERY_MOUNT_SPLIT_OUTPUT");
    let notes = "                for note in range(16) key=note:\n                  column:\n                    text(\"/*control.mount*/\")\n                    text(\"Entry {note}\")\n";
    assert_eq!(source.matches(notes).count(), 1);
    let plain = source
        .replace(notes, "                text(\"/*control.mount*/\")\n")
        .replace(", navigationSplit=260", "")
        .replace("  notfound\n", "  notfound render=build\n");
    delivery_variant(&plain, "EXACT_DELIVERY_MOUNT_PLAIN_OUTPUT");
    let strip = "                      if strips:\n                        column(height=20, width=100, overflow-x=\"auto\", testId=\"strip-{flipped ? rows - 1 - row : row}\"):\n                          box(height=10, width=400, flex-shrink=0)\n";
    let strip = strip
        .lines()
        .map(|line| &line[2..])
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    assert_eq!(source.matches(&strip).count(), 1);
    let fixed = plain.replace(&strip, "");
    let parent = "              column(testId=\"catalogue\"):\n";
    assert_eq!(fixed.matches(parent).count(), 1);
    delivery_variant(&fixed, "EXACT_DELIVERY_MOUNT_SMALL_OUTPUT");
    let sibling = format!(
        "{parent}                scroll(height=20, testId=\"peer\"):\n                  box(height=100, min-height=100)\n"
    );
    delivery_variant(
        &fixed.replace(parent, &sibling),
        "EXACT_DELIVERY_MOUNT_SIBLING_OUTPUT",
    );
}

#[test]
fn delivery_scroll_membership() {
    delivery_variant(
        include_str!("fixtures/scroll-membership.contract"),
        "EXACT_DELIVERY_SCROLL_MEMBERSHIP_OUTPUT",
    );
}

#[test]
fn delivery_virtual_scroll_membership() {
    let source = include_str!("fixtures/scroll-membership.contract");
    let slots = "component App\n";
    let visit = "                  scroll height=70 testId=\"svg-scroll\"";
    assert_eq!(source.matches(slots).count(), 1);
    assert_eq!(source.matches(visit).count(), 1);
    let source = source
        .replace(slots, "shape Viewport\n  width: number\n\ncomponent App\n  resource viewport = exactViewport() as shape Viewport\n")
        .replace(visit, concat!(
            "                  text `${viewport.width}`\n",
            "                  list virtualized=true estimated-item-height=40 height=40\n",
            "                    for item in range(rows) key=item\n",
            "                      scroll height=40 testId=\"virtual-row\"\n",
            "                        box height=200 min-height=200\n",
            "                  scroll height=70 testId=\"svg-scroll\"",
        ));
    delivery_variant(&source, "EXACT_DELIVERY_VIRTUAL_SCROLL_OUTPUT");
}

fn tabless_mount() -> String {
    let source = include_str!("../../apps/web-fixture/delivery-mount/app.contract");
    let tabs =
        "      for tab in nav.tabs key=tab.name:\n        for visit in tab.stack key=visit.id:\n";
    assert_eq!(source.matches(tabs).count(), 1);
    let (before, rows) = source.split_once(tabs).unwrap();
    let before = before
        .replace("  tab catalogue", "  catalogue")
        .replace("  tab elsewhere \"/elsewhere\"\n", "");
    let rows = rows
        .lines()
        .map(|line| line.strip_prefix("  ").expect("an indented visit row"))
        .collect::<Vec<_>>()
        .join("\n");
    let pane = "column(navigationKey=\"{visit.id}\"):";
    let wrapper = format!("        {pane}\n");
    assert_eq!(rows.matches(&wrapper).count(), 1);
    let mut rows = rows.replace(&wrapper, "");
    for (name, split) in [("catalogue", ", navigationSplit=260"), ("detail", "")] {
        let arm = format!("          if visit.name == \"{name}\":");
        assert_eq!(rows.matches(&arm).count(), 1);
        let split_pane = pane.replace("):", &format!("{split}):"));
        rows = rows.replace(&arm, &format!("{}\n          {split_pane}", &arm[2..]));
    }
    format!("{before}      for visit in stack(nav) key=visit.id:\n{rows}\n")
}

#[test]
fn delivery_outlet_publications() {
    let source = include_str!("../../apps/web-fixture/delivery-turn/app.contract");
    let key = "main(navigationKey=\"{nav.current.id}\"";
    assert_eq!(source.matches(key).count(), 1);
    let source = source.replace(
        key,
        "main(navigationKey=answer.pending ? \"{nav.current.id}\" : \"0\"",
    );
    delivery_variant(&source, "EXACT_DELIVERY_OUTLET_OUTPUT");
}

#[test]
fn delivery_covered_publications() {
    delivery_variant(
        include_str!("fixtures/delivery-covered.contract"),
        "EXACT_DELIVERY_COVERED_OUTPUT",
    );
}

fn delivery_variant(source: &str, output: &str) {
    let app = tempfile::tempdir().unwrap();
    std::fs::write(app.path().join("app.contract"), source).unwrap();
    let mut manifest: serde_json::Value = serde_json::from_str(include_str!(
        "../../apps/web-fixture/delivery-turn/app.json"
    ))
    .unwrap();
    if source.lines().any(|l| {
        (l.starts_with("component ") || l.starts_with("routes ")) && !l.trim_end().ends_with(':')
    }) {
        manifest.as_object_mut().unwrap().remove("contractEdition");
    }
    std::fs::write(
        app.path().join("app.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    publish_app(app.path(), output);
}

fn publish(fixture: &str, output: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    publish_app(&root.join("apps/web-fixture").join(fixture), output);
}

fn publish_app(app: &Path, output: &str) {
    publish_to(app, std::env::var_os(output).map(PathBuf::from));
}

fn publish_to(app: &Path, output: Option<PathBuf>) {
    let temp = tempfile::tempdir().unwrap();
    let out = output.unwrap_or_else(|| temp.path().into());
    for (mode, development) in [("release", false), ("development", true)] {
        let dest = out.join(mode);
        let result = exact_static_web::build(&exact_static_web::Build {
            app: app.into(),
            out: dest.clone(),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{mode}: {:?}", result.findings);
        let html = std::fs::read_to_string(dest.join("index.html")).unwrap();
        assert_eq!(html.contains("r.turnWork=$work;"), development);
    }
}
