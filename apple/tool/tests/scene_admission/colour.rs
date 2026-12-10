fn colour_source(name: &str, contract: &str) -> Result<PathBuf> {
    let dir = root().join(format!(
        "target/scene-admission/{name}-{}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    fs::write(dir.join("app.json"), include_str!("app.json")).map_err(|e| e.to_string())?;
    let path = dir.join("app.contract");
    fs::write(&path, contract).map_err(|e| e.to_string())?;
    Ok(path)
}

fn colour_products(
    name: &str,
    source: &Path,
    mut check: impl FnMut(&mut pool::Device, &Product) -> Result<()>,
) -> Result<()> {
    build::prebuild(true)?;
    let mut device = pool::Device::lease(
        Holder::current(name, source.parent().unwrap())?,
        "org.exact.skeleton.scene-admission.release",
        true,
        |_| Ok(()),
    )?;
    let mut failures = Vec::new();
    for development in [false, true] {
        let product = build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "scene-admission",
            source,
        )?;
        device.install(&product)?;
        if let Err(error) = check(&mut device, &product) {
            failures.push(format!("development={development}: {error}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n").into())
    }
}

#[test]
#[ignore = "reads the actually mounted UIKit border colours"]
fn inset_border_presents_the_shaded_role_fallback() -> Result<()> {
    use exact_kernel_style::style::roles::{role, role_pair, Column};
    let exact_kernel_style::ColorValue::LightDark(light, dark) =
        role_pair(role("-exact-fill").unwrap(), Column::Apple)
    else {
        panic!("the fill role has a fallback pair")
    };
    let source = colour_source("inset-role", &format!(concat!(
        "component App\n  view\n    column\n",
        "      box width=60 height=20 border-top-width=4 border-top-style=\"inset\" border-top-color=\"-exact-fill\" aria-label=\"Role border\"\n",
        "      box width=60 height=20 border-top-width=4 border-top-style=\"inset\" border-top-color=\"light-dark(#{:08x}, #{:08x})\" aria-label=\"Literal border\"\n",
    ), light.0, dark.0))?;
    colour_products("inset-role", &source, |device, product| {
        let (tree, _) = launch(
            device,
            product,
            "inset-role.json",
            &["--inset-colours"],
            None,
        )?;
        let borders = &tree["insetColours"];
        if borders[0][0].as_array().is_none_or(|rgba| rgba.len() != 4) || borders[0] != borders[1] {
            return Err(format!(
                "expected role and literal fallback to paint the same inset edge: {tree}"
            )
            .into());
        }
        eprintln!(
            "UIKit inset edges have matching shaded RGBA: {}",
            borders[0]
        );
        Ok(())
    })
}

#[test]
#[ignore = "passes a whole hostless role revision to the simulator fixture decoder"]
fn literal_fixture_refuses_a_role_revision() -> Result<()> {
    use exact_scene::{ColourRole, ColourRoles, Item, Kind, Node, Paint, Producer, Tables};
    let source = colour_source(
        "colour-schema",
        "component App\n  view\n    box width=40 height=20 background-color=\"red\"\n",
    )?;
    let fixture = |role| {
        let mut tables = Tables {
            roots: vec![1],
            items: vec![Item {
                node: Node {
                    node: 1,
                    generation: 1,
                    kind: Kind::Box as u32,
                    ..Node::default()
                },
                children: vec![],
            }],
            ..Tables::default()
        };
        let background = if role { 0 } else { 0xff0000ff };
        let paint = Paint {
            node: 1,
            background_light: background,
            background_dark: background,
            ..Paint::default()
        };
        tables.sides.paints.insert(1, (paint, String::new()));
        if role {
            let row = ColourRoles {
                node: 1,
                background: ColourRole::Fill,
                ..ColourRoles::default()
            };
            tables.sides.colour_roles.insert(1, (row, String::new()));
        }
        Producer::new(1, 1).unwrap().next(tables).unwrap().unwrap()
    };
    let literal = fixture(false);
    let role = fixture(true);
    assert_eq!(
        role.colour_roles.len(),
        1,
        "the producer must supply a role row"
    );
    assert_eq!(role.header.whole, 1);
    colour_products("colour-schema", &source, |device, product| {
        let documents = device.documents(product)?;
        fs::create_dir_all(&documents).map_err(|e| e.to_string())?;
        for (name, revision) in [("literal", &literal), ("role", &role)] {
            fs::write(
                documents.join(format!("{name}.json")),
                serde_json::to_vec(revision).unwrap(),
            )
            .map_err(|e| e.to_string())?;
        }
        let (tree, _) = launch(
            device,
            product,
            "colour-schema.json",
            &["--literal-colour-fixture"],
            None,
        )?;
        if tree["fixtureAccepted"] != json!(["accepted", "refused"]) {
            return Err(format!(
                "literal decoder must refuse the role field: {}",
                tree["fixtureAccepted"]
            )
            .into());
        }
        eprintln!(
            "literal UIKit fixture accepted the literal revision and refused the role revision"
        );
        Ok(())
    })
}
