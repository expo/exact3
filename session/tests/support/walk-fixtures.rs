use std::path::Path;

/// Add the editing surface to a copy: the measured fixture keeps its publication.
pub fn feed(app: &Path, original: &Path) {
    exact_session::copy_app(original, app).unwrap();
    let path = app.join("app.contract");
    let source = std::fs::read_to_string(&path).unwrap();
    let anchor = "    column:\n";
    assert_eq!(
        source.matches(anchor).count(),
        1,
        "the fixture's walk anchor"
    );
    let (head, body) = source.split_once(anchor).unwrap();
    let nested = body
        .lines()
        .map(|line| format!("  {line}\n"))
        .collect::<String>();
    let header = "    column:\n      column gap=8 testId=\"catalogue\" aria-label=[\n        \"Feed catalogue\"\n      ].join(\"\"):\n";
    let surface = format!("{head}{header}{nested}");
    assert_eq!(
        surface
            .matches("text `${feed.length}` testId=\"count\"")
            .count(),
        1
    );
    let surface = surface.replace(
        "text `${feed.length}` testId=\"count\"",
        "text `${feed.length}` color=\"feed.ink\" testId=\"count\"",
    );
    let anchor = "            text entry.title testId=`row-${entry.id}`";
    assert_eq!(
        surface.matches(anchor).count(),
        1,
        "the fixture's keyed row anchor"
    );
    let surface = surface.replace(anchor,
        "            column gap=8 testId=\"entry\" aria-label=[\n              \"Feed entry\"\n            ].join(\"\"):\n              text entry.title color=\"feed.ink\" testId=`row-${entry.id}`\n              text entry.id testId=`id-${entry.id}`");
    let surface = surface
        .lines()
        .map(|line| {
            if line.contains(" testId=") {
                assert_eq!(line.matches(" testId=").count(), 1);
                line.replacen(
                    " testId=",
                    " opacity=0.9 background-color=\"feed.wash\" testId=",
                    1,
                )
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let anchor = "    column:\n";
    assert_eq!(surface.matches(anchor).count(), 1);
    let surface = surface.replacen(anchor, "    column direction=\"ltr\":\n", 1);
    std::fs::write(path, surface).unwrap();
    std::fs::write(
        app.join("walk.json"),
        r#"[{"id":"1","title":"One"},{"id":"2","title":"Two"}]"#,
    )
    .unwrap();
    std::fs::write(
        app.join("app.forma"),
        "forma feed\n\ntheme\n  feed.ink = #1d4ed8  scheme=fixed\n  feed.base = #ffffff  scheme=fixed\n  feed.wash = feed.base  scheme=fixed\n",
    )
    .unwrap();
}

pub fn notes(app: &Path) {
    let path = app.join("app.contract");
    let text = std::fs::read_to_string(&path).unwrap();
    let anchor = "h1 \"Page not found\"";
    assert_eq!(text.matches(anchor).count(), 1);
    std::fs::write(
        path,
        text.replace(anchor, "h1 \"Page not found\" color=\"note.ink\""),
    )
    .unwrap();
}
