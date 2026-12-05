use super::*;
fn decorations() -> Vec<String> {
    let table: Value =
        serde_json::from_str(include_str!("../../../../scene/tables/schema.json")).unwrap();
    table["enums"]["TextDecorationLine"]["values"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}
#[test]
fn ink_styles_are_admitted_for_every_interface_value() {
    let table: Value =
        serde_json::from_str(include_str!("../../../../scene/tables/schema.json")).unwrap();
    for (property, kind) in [
        ("text-decoration-line", "TextDecorationLine"),
        ("font-style", "FontStyle"),
        ("font-variant-numeric", "FontVariantNumeric"),
    ] {
        for value in table["enums"][kind]["values"].as_array().unwrap() {
            let plan = contract::compile(&format!(
                "component App\n  view\n    text \"0123456789\" {property}=\"{}\"\n",
                value.as_str().unwrap()
            ))
            .unwrap();
            assert!(
                exact_apple_tool::selection::style_refusals(&plan).is_empty(),
                "{property} {value}"
            );
        }
    }
}
fn fixture() -> String {
    let mut s=String::from("routes nav\n  home \"/\"\nstyle Empty\n  flex-shrink=0\nstyle Under\n  text-decoration-line=\"underline\"\nstyle Inherited\n  font-style=\"italic\" font-variant-numeric=\"tabular-nums\" text-decoration-line=\"underline\"\ncomponent App\n  state stage = 0\n  action advance\n    stage = stage + 1\n  view\n    column align-items=\"start\"\n      button press=advance testId=\"advance\"\n        text \"Next\"\n");
    let values = decorations();
    for (i, d) in values.iter().enumerate() {
        s+=&format!("      text \"Ag 0123456789\" font-size=24 text-decoration-line=(stage == 0 ? \"{d}\" : stage == 1 ? \"{}\" : \"none\") testId=\"d{i}\"\n",values[(i+1)%values.len()]);
    }
    s+="      text \"Ag 0123456789\" font-size=24 font-style=(stage == 0 ? \"italic\" : \"normal\") testId=\"italic\"\n      text \"0123456789\" font-size=24 font-variant-numeric=(stage == 0 ? \"tabular-nums\" : \"normal\") testId=\"numeric\"\n      text \"Ag 0123456789\" font-size=24 font-weight=600 font-style=(stage == 0 ? \"italic\" : \"normal\") font-variant-numeric=(stage == 0 ? \"tabular-nums\" : \"normal\") text-decoration-line=(stage == 0 ? \"underline line-through\" : \"none\") testId=\"combined\"\n      text \"Ag 0123456789\" font-size=24 class=(stage == 0 ? Under : Empty) testId=\"remove-underline\"\n      column class=(stage == 0 ? Inherited : Empty)\n        text \"Ag 0123456789\" font-size=24 text-decoration-line=\"none\" testId=\"inherited-ink\"\n      text \"Ag 0123456789\" font-style=(stage == 0 ? \"italic\" : \"normal\") font-variant-numeric=\"tabular-nums\" testId=\"dynamic\"\n";
    s
}
#[test]
fn ink_fixture_compiles() {
    contract::compile(&fixture()).unwrap();
}
#[test]
#[ignore = "reads UIKit font traits, numeric features, digit advances and decoration pixels"]
fn ink_presented() -> Result<()> {
    use std::{cell::RefCell, collections::BTreeSet};
    let sizes = RefCell::new(BTreeSet::new());
    super::type_support::presented(
        "text-ink",
        fixture(),
        |stage| {
            let mut cases = vec![];
            let values = decorations();
            let reference = |text: &str,
                             weight: Option<u32>,
                             italic: bool,
                             numeric: bool,
                             decoration: &str,
                             dynamic: bool| json!({"text":text,"size":if dynamic{0}else{24},"dynamic":dynamic,"weight":weight,"alignment":4,"geometry":true,"italic":italic,"numeric":numeric,"underline":decoration.contains("underline"),"strike":decoration.contains("line-through")});
            for (i, d) in values.iter().enumerate() {
                let d = if stage == 0 {
                    d.as_str()
                } else if stage == 1 {
                    values[(i + 1) % values.len()].as_str()
                } else {
                    "none"
                };
                cases.push((
                    format!("d{i}"),
                    reference("Ag 0123456789", None, false, false, d, false),
                ));
            }
            cases.push((
                "italic".into(),
                reference("Ag 0123456789", None, stage == 0, false, "none", false),
            ));
            cases.push((
                "numeric".into(),
                reference("0123456789", None, false, stage == 0, "none", false),
            ));
            cases.push((
                "combined".into(),
                reference(
                    "Ag 0123456789",
                    Some(600),
                    stage == 0,
                    stage == 0,
                    if stage == 0 {
                        "underline line-through"
                    } else {
                        "none"
                    },
                    false,
                ),
            ));
            cases.push((
                "remove-underline".into(),
                reference(
                    "Ag 0123456789",
                    None,
                    false,
                    false,
                    if stage == 0 { "underline" } else { "none" },
                    false,
                ),
            ));
            cases.push((
                "inherited-ink".into(),
                reference(
                    "Ag 0123456789",
                    None,
                    stage == 0,
                    stage == 0,
                    if stage == 0 { "underline" } else { "none" },
                    false,
                ),
            ));
            cases.push((
                "dynamic".into(),
                reference("Ag 0123456789", None, stage == 0, true, "none", true),
            ));
            cases
        },
        &[
            ("tabular-figures-dropped", "numeric"),
            ("underline-missing", "underline"),
            ("italic-dropped", "italic"),
        ],
        |row| {
            let mut failed = vec![];
            for (field, expected) in [
                ("italic", "expectedItalic"),
                ("numeric", "expectedNumeric"),
                ("underline", "expectedUnderline"),
                ("strike", "expectedStrike"),
            ] {
                if row[field].is_null() || row[field] != row[expected] {
                    failed.push(field.into());
                }
            }
            if !matches!((row["fontSize"].as_f64(),row["expectedFontSize"].as_f64()),(Some(a),Some(b)) if (a-b).abs()<1e-6)
            {
                failed.push("font-size".into());
            }
            if row["expectedNumeric"] == true {
                let advances = row["digitAdvances"].as_array();
                if !advances.is_some_and(|a| {
                    a.len() == 10
                        && a[0].as_f64().is_some_and(|w| {
                            w > 0.
                                && a.iter()
                                    .all(|x| x.as_f64().is_some_and(|x| (x - w).abs() < 1e-6))
                        })
                }) {
                    failed.push("numeric-advances".into());
                }
            }
            if row["dynamic"] == true {
                if let Some(size) = row["fontSize"].as_f64() {
                    sizes.borrow_mut().insert((size * 64.) as u32);
                }
            }
            failed
        },
        (decorations().len() + 6) * 3 * 4 * 4,
    )?;
    assert_eq!(
        sizes.borrow().len(),
        2,
        "Dynamic Type must actually exercise two text sizes"
    );
    Ok(())
}
