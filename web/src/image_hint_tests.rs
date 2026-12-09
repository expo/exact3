use std::path::Path;

fn publish(attrs: &str, stateful: bool) -> Result<String, String> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello/app.json"),
        )
        .unwrap()
        .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .unwrap();
    let state = if stateful {
        "  state source: string = \"/hero.png\"\n"
    } else {
        ""
    };
    let source = if stateful { "source" } else { "\"/hero.png\"" };
    std::fs::write(
        dir.path().join("app.contract"),
        format!("component Hints\n{state}  view\n    image {source} {attrs}\n"),
    )
    .unwrap();
    let result = crate::build(&crate::Build {
        app: dir.path().into(),
        out: dir.path().join("site"),
        development: false,
        fragment: None,
    });
    if result.exit_code != 0 {
        return Err(format!("{:?}", result.findings));
    }
    Ok(std::fs::read_to_string(dir.path().join("site/index.html")).unwrap())
}

fn accepts(html: &str, loading: &str, priority: Option<&str>) -> bool {
    let image = html
        .split("<img")
        .nth(1)
        .unwrap()
        .split('>')
        .next()
        .unwrap();
    image.matches(" loading=").count() == 1
        && image.contains(&format!(" loading=\"{loading}\""))
        && image.contains(" decoding=\"async\"")
        && match priority {
            Some(p) => {
                image.matches(" fetchpriority=").count() == 1
                    && image.contains(&format!(" fetchpriority=\"{p}\""))
            }
            None => !image.contains("fetchpriority="),
        }
}

#[test]
#[ignore = "hourly: authored image hints and defaults"]
fn authored_image_hints_and_defaults() {
    for stateful in [false, true] {
        for loading in ["lazy", "eager"] {
            for priority in ["high", "low", "auto"] {
                let html = publish(
                    &format!("loading=\"{loading}\" fetchpriority=\"{priority}\""),
                    stateful,
                )
                .unwrap();
                assert!(accepts(&html, loading, Some(priority)), "{html}");
            }
        }
        assert!(accepts(&publish("", stateful).unwrap(), "lazy", None));
    }
}

#[test]
fn seeded_eager_hero_emitted_lazy_and_unsaid_priority_are_refused() {
    let hero = publish("loading=\"eager\" fetchpriority=\"high\"", false).unwrap();
    assert!(accepts(&hero, "eager", Some("high")));
    assert!(!accepts(
        &hero.replace("loading=\"eager\"", "loading=\"lazy\""),
        "eager",
        Some("high")
    ));
    let unsaid = publish("", false).unwrap();
    assert!(accepts(&unsaid, "lazy", None));
    assert!(!accepts(
        &unsaid.replace("<img", "<img fetchpriority=\"auto\""),
        "lazy",
        None
    ));
}

#[test]
fn seeded_invalid_image_hint_does_not_compile() {
    for (name, allowed) in [
        ("loading", ["lazy", "eager"].as_slice()),
        ("fetchpriority", ["high", "low", "auto"].as_slice()),
    ] {
        let error = publish(&format!("{name}=\"invalid\""), false).unwrap_err();
        assert!(allowed.iter().all(|v| error.contains(v)), "{error}");
    }
}
