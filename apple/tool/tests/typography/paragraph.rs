use super::*;
const WORDS: &str = "Ag 12 Ag 12 Ag 12 Ag 12";
const SPACES: &str = "  Ag\t12\nAg\t12  ";
fn whites() -> Vec<String> {
    let table: Value =
        serde_json::from_str(include_str!("../../../../scene/tables/schema.json")).unwrap();
    let values: Vec<_> = table["enums"]["WhiteSpace"]["values"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert!(
        values.len() >= 5,
        "every required whitespace mode must remain in the interface"
    );
    values
}
#[test]
fn paragraph_styles_are_admitted_for_every_css_whitespace_mode() {
    for white in whites() {
        let plan=contract::compile(&format!("component App\n  view\n    text \"Ag 12\" line-clamp=2 text-overflow=\"ellipsis\" white-space=\"{white}\"\n")).unwrap();
        assert!(
            exact_apple_tool::selection::style_refusals(&plan).is_empty(),
            "{white}"
        );
    }
}
fn fixture() -> String {
    let mut s=String::from("routes nav\n  home \"/\"\nstyle Empty\n  flex-shrink=0\nstyle Clamp\n  line-clamp=2 text-overflow=\"ellipsis\" white-space=\"normal\"\ncomponent App\n  state stage = 0\n  action advance\n    stage = stage + 1\n  view\n    column align-items=\"start\"\n      button press=advance testId=\"advance\"\n        text \"Next\"\n");
    s+=&format!("      text \"{WORDS}\" width=90 font-size=24 line-height=\"32px\" line-clamp=(stage == 0 ? 2 : stage == 1 ? 3 : 0) text-overflow=(stage == 0 ? \"ellipsis\" : \"clip\") white-space=\"normal\" testId=\"clamp\"\n");
    let whites = whites();
    for i in 0..whites.len() {
        s+=&format!("      text \"  Ag\\t12\\nAg\\t12  \" width=90 font-size=24 line-height=\"32px\" white-space=(stage == 0 ? \"{}\" : stage == 1 ? \"{}\" : \"normal\") testId=\"white{i}\"\n",whites[i],whites[(i+1)%whites.len()]);
    }
    s+=&format!("      text \"{WORDS}\" width=90 font-size=24 line-height=\"32px\" white-space=\"nowrap\" text-overflow=\"ellipsis\" testId=\"tail\"\n");
    s+=&format!("      text \"{WORDS}\" width=90 font-size=24 line-height=\"32px\" class=(stage == 0 ? Clamp : Empty) testId=\"remove\"\n");
    s
}
#[test]
fn paragraph_fixture_compiles() {
    contract::compile(&fixture()).unwrap();
}
#[test]
#[ignore = "reads wrapping, clamping and whitespace from independently configured UIKit labels"]
fn paragraph_presented() -> Result<()> {
    build::prebuild_resident()?;
    let name = format!("paragraph-{}", std::process::id());
    let out = root().join("target").join(&name);
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let source = out.join("app.contract");
    let reference = out.join("reference.json");
    fs::write(&source, fixture()).map_err(|e| e.to_string())?;
    fs::copy(root().join("apps/notes/app.json"), out.join("app.json"))
        .map_err(|e| e.to_string())?;
    let product = build::build_resident_from(&name, &out.join("product"), &source)?;
    let mut device = Simulator::named(&name)?;
    let socket = std::path::PathBuf::from(format!("/tmp/ex3-pg-{}.sock", std::process::id()));
    let result = (|| -> Result<()> {
        device.install(&product)?;
        let mut failures = vec![];
        let mut observations = vec![];
        for (scheme, category) in [
            ("light", "large"),
            ("dark", "large"),
            ("light", "extra-extra-extra-large"),
            ("dark", "extra-extra-extra-large"),
        ] {
            for (option, value) in [("appearance", scheme), ("content_size", category)] {
                exact_apple_tool::sdk_tool(
                    "xcrun",
                    &exact_apple_tool::strings(&["simctl", "ui", &device.id, option, value]),
                )?;
            }
            for seed in [
                "",
                "three-lines-in-two-line-box",
                "white-space-not-collapsed",
                "ellipsis-dropped",
            ] {
                let pid = device.start(
                    &product,
                    &[
                        "--applier-seed",
                        seed,
                        "--host-socket",
                        socket.to_str().unwrap(),
                        "--host-witness",
                        out.join("witness").to_str().unwrap(),
                        "--text-reference",
                        reference.to_str().unwrap(),
                    ],
                )?;
                let checked = (|| -> Result<Vec<String>> {
                    let mut stream = connect(&socket)?;
                    exchange(&mut stream, Record::Open("/".into()), None)?;
                    let mut errors = vec![];
                    for stage in 0..3 {
                        let mut cases = vec![(
                            "clamp".to_string(),
                            WORDS.to_string(),
                            if stage == 0 {
                                2
                            } else if stage == 1 {
                                3
                            } else {
                                0
                            },
                            if stage == 0 { 4 } else { 0 },
                            4,
                        )];
                        let whites = whites();
                        for i in 0..whites.len() {
                            let w = if stage == 2 {
                                "normal"
                            } else {
                                &whites[(i + stage) % whites.len()]
                            };
                            let text = match w {
                                "normal" | "nowrap" => "Ag 12 Ag 12",
                                "pre" | "pre-wrap" => SPACES,
                                "pre-line" => "Ag 12\nAg 12",
                                _ => panic!("reference needs whitespace mode {w}"),
                            };
                            cases.push((
                                format!("white{i}"),
                                text.into(),
                                if w == "nowrap" { 1 } else { 0 },
                                if w == "nowrap" || w == "pre" { 2 } else { 0 },
                                4,
                            ));
                        }
                        cases.push(("tail".into(), WORDS.into(), 1, 4, 4));
                        cases.push((
                            "remove".into(),
                            WORDS.into(),
                            if stage == 0 { 2 } else { 0 },
                            if stage == 0 { 4 } else { 0 },
                            4,
                        ));
                        for (id, text, clamp, mode, alignment) in cases {
                            let answer = exchange(
                                &mut stream,
                                Record::Style {
                                    test_id: id.clone(),
                                    property: "text_color".into(),
                                },
                                Some((
                                    &reference,
                                    json!({"text":text,"size":24,"weight":null,"alignment":alignment,"lineHeight":32,"geometry":true,"width":90,"clamp":clamp,"mode":mode}),
                                )),
                            )?;
                            let row = &answer["textStyle"];
                            let expected_lines = if id == "tail" {
                                1
                            } else if id == "clamp" {
                                stage + 2
                            } else if id == "remove" {
                                if stage == 0 {
                                    2
                                } else {
                                    4
                                }
                            } else {
                                if clamp == 1 {
                                    1
                                } else {
                                    2
                                }
                            };
                            assert_eq!(
                                row["expectedLineCount"].as_u64(),
                                Some(expected_lines as u64),
                                "reference did not accept the declared line count for {id}: {row}"
                            );
                            assert_eq!(
                                row["expectedGeometry"]["inkLineCount"].as_u64(),
                                Some(expected_lines as u64),
                                "the reference must draw every declared line"
                            );
                            let mut refused = super::typography::geometry(row);
                            if row["inkLineCount"].as_u64() != Some(expected_lines as u64) {
                                refused.push("inkLineCount".into());
                            }
                            refused.extend(compare(row).into_iter().map(String::from));
                            for (a, b) in [
                                ("numberOfLines", "expectedNumberOfLines"),
                                ("lineBreakMode", "expectedLineBreakMode"),
                            ] {
                                if row[a].is_null() || row[a] != row[b] {
                                    refused.push(a.into());
                                }
                            }
                            errors.extend(refused.iter().map(|e| format!("{stage} {id}: {e}")));
                            observations.push(json!({"scheme":scheme,"category":category,"seed":seed,"stage":stage,"id":id,"readback":row,"failures":refused}));
                        }
                        if stage < 2 {
                            exchange(&mut stream, Record::Press("advance".into()), None)?;
                        }
                    }
                    Ok(errors)
                })();
                device.stop(pid)?;
                let _ = fs::remove_file(&socket);
                let errors = checked?;
                if seed.is_empty() {
                    failures.extend(errors);
                } else {
                    let required = match seed {
                        "white-space-not-collapsed" => "text",
                        "ellipsis-dropped" => "lineBreakMode",
                        _ => "clamp",
                    };
                    assert!(
                        errors.iter().any(|e| e.contains(required)),
                        "native paragraph mutation {seed} escaped acceptance"
                    );
                    eprintln!(
                        "native mutation {seed} refused: {} mismatches",
                        errors.len()
                    );
                }
            }
        }
        assert_eq!(observations.len(), (whites().len() + 3) * 3 * 4 * 4);
        fs::write(
            out.join("readback.json"),
            serde_json::to_vec_pretty(&observations).unwrap(),
        )
        .map_err(|e| e.to_string())?;
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        eprintln!("384 paragraph readbacks; all five whitespace modes, clamp and ellipsis agree with UIKit");
        Ok(())
    })();
    device.delete()?;
    let _ = fs::remove_file(&socket);
    result
}
