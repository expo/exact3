//! Check the compiler's development records beside its ordinary plan && map.
use contract_lower::CaptureSites;
use exact_plan::bytecode as vm;
use exact_plan::{Opcode, Operand, Plan};
use serde_json::{json, Value as Json};
use std::{
    fs,
    path::{Path, PathBuf},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("contract-attribute-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn capture(path: &Path) -> (Plan, contract::SourceMap, Vec<u8>, Json) {
    let (plan, map) =
        contract::SourceMap::compile_path_capturing(path, CaptureSites::Selection).unwrap();
    let map = map.unwrap();
    let bytes = plan.encode();
    assert!(
        bytes == contract::compile_path(path).unwrap().encode(),
        "selection changed plan bytes"
    );
    let table = map.selection_table(&bytes, path.parent().unwrap()).unwrap();
    let payload = match &table[..4] {
        b"XST\x02" => {
            let start = 40 + u32::from_le_bytes(table[36..40].try_into().unwrap()) as usize;
            serde_json::from_slice(&table[start..table.len() - 32]).unwrap()
        }
        b"XST\x01" => Json::Null,
        header => panic!("unexpected development table header: {header:?}"),
    };
    (plan, map, table, payload)
}

#[test]
fn arm_capture_leaves_all_other_conditionals_without_records() {
    let cases = [
        (
            "class",
            "style Shared\n  gap=0\nstyle Other\n  gap=12\n",
            "column class=(flag ? Shared : Other)",
        ),
        (
            "same-name class binding",
            "style Shared\n  gap=4\n",
            "column class=Shared gap=(flag ? 0 : 12)",
        ),
        ("second binding", "", "column gap=(flag ? 0 : 12) row-gap=4"),
        (
            "generated binding",
            "",
            r#"column navigationSplit="placeholder" display=(flag ? "grid" : "flex")"#,
        ),
        (
            "transform",
            "",
            r#"box transform=(flag ? "translateX(1px)" : "translateX(2px)")"#,
        ),
        (
            "animation-duration",
            "keyframes fade\n  to opacity=0.5\n",
            r#"box animation-name="fade" animation-duration=(flag ? "1s" : "2s")"#,
        ),
        ("transform function", "", "box scale=(flag ? 1 : 2)"),
        ("shorthand", "", "box padding=(flag ? 1 : 2)"),
        (
            "negated expression",
            "",
            "box margin-top=(flag ? -(12) : - 9)",
        ),
        (
            "comparison of bools",
            "",
            "column gap=(flag == true ? 0 : 12)",
        ),
        (
            "logical expression",
            "",
            "column gap=(flag && true ? 0 : 12)",
        ),
        ("literal condition", "", "column gap=(true ? 0 : 12)"),
        ("nested", "", "column gap=(flag ? 0 : (flag ? 12 : 6))"),
        ("comparison", "", "column gap=(count > 0 ? 0 : 12)"),
        ("quoted", "", r#"column gap=(flag ? "0px" : "12px")"#),
        ("token", "", r#"column gap=(flag ? "choice.space" : 12)"#),
        (
            "interpolation",
            "",
            "column gap=(flag ? `${count}px` : \"12px\")",
        ),
    ];
    let tmp = Scratch::new("excluded-forms");
    let path = tmp.0.join("app.contract");
    fs::write(
        tmp.0.join("app.forma"),
        "forma conditional\n\ntheme\n  choice.space = 14px\n",
    )
    .unwrap();
    let mut failures = Vec::new();
    for (name, declarations, node) in cases {
        fs::write(&path, format!("{declarations}component App\n  state flag = true\n  state count = 2\n  view\n    column\n      {node}\n")).unwrap();
        let (plan, _, table, payload) = capture(&path);
        let (other, mapped) = contract::compile_path_mapped(&path).unwrap();
        assert_eq!(plan.encode(), other.encode(), "{name}: mapped plan changed");
        let has_arms = payload.get("arm_program").is_some()
            || payload.get("attribute_rows").is_some()
            || payload["rows"]
                .as_object()
                .is_some_and(|rows| rows.values().any(|row| row.get("arms").is_some()));
        if has_arms || table != mapped.selection_table(&other.encode(), &tmp.0).unwrap() {
            failures.push(name);
        }
    }
    assert!(
        failures.is_empty(),
        "non-admitted forms carried arm records: {failures:?}"
    );
}

fn check_width(payload: &Json, size: usize) -> Result<usize, &'static str> {
    let rows = payload["attribute_rows"]
        .as_object()
        .ok_or("missing attribute rows")?;
    if rows.len() != size {
        return Err("one record must identify each authored attribute");
    }
    let bytes = payload["arm_program"]["code"]
        .as_str()
        .ok_or("missing arm evaluator")?
        .len()
        / 2;
    if bytes != 34 * size || rows.values().any(|row| row["arms"][0]["winner"][1] != 34) {
        return Err("one winner must add exactly 34 bytes");
    }
    Ok(bytes)
}

fn check_string_operands(payload: &Json) -> Result<(), &'static str> {
    if payload["arm_program"]["strings"] != json!([]) {
        return Err("arm program has a string table");
    }
    let hex = payload["arm_program"]["code"]
        .as_str()
        .ok_or("missing arm evaluator")?;
    let code = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect::<Vec<_>>();
    for winner in code.chunks_exact(34) {
        for instruction in vm::instructions(winner) {
            let instruction = instruction.map_err(|_| "invalid winner bytecode")?;
            if instruction.op.operands().contains(&Operand::Str) {
                return Err("winner references the string table");
            }
        }
    }
    Ok(())
}

#[test]
fn winner_code_is_fixed_width_and_the_suffix_is_linear() {
    let tmp = Scratch::new("winner-width");
    let path = tmp.0.join("app.contract");
    for size in [1, 8, 64] {
        let mut source = String::from("component App\n  state flag = true\n  view\n    column\n");
        source.push_str("      column margin-top=(flag ? -(12) : - 9)\n");
        source.push_str(&"      column gap=(!flag ? 0 : 12)\n".repeat(size));
        fs::write(&path, source).unwrap();
        let start = std::time::Instant::now();
        let (_, _, _, payload) = capture(&path);
        let bytes = check_width(&payload, size).unwrap();
        check_string_operands(&payload).unwrap();
        if size == 8 {
            let mut extra = payload.clone();
            let mut code = payload["arm_program"]["code"].as_str().unwrap().to_owned();
            code.push_str("00");
            extra["arm_program"]["code"] = json!(code);
            let error = check_width(&extra, size).unwrap_err();
            assert_eq!(error, "one winner must add exactly 34 bytes");
            println!("extra evaluator byte refused: {error}");

            let mut with_string = payload.clone();
            let mut code = payload["arm_program"]["code"].as_str().unwrap().to_owned();
            code.replace_range(..2, &format!("{:02x}", Opcode::Str as u8));
            with_string["arm_program"]["code"] = json!(code);
            check_width(&with_string, size).unwrap();
            let error = check_string_operands(&with_string).unwrap_err();
            assert_eq!(error, "winner references the string table");
            println!("string operand refused: {error}");
        }
        println!(
            "{size} attributes, {bytes} evaluator bytes, {:?}",
            start.elapsed()
        );
    }
}

#[test]
fn a_new_selection_envelope_costs_only_its_own_source_digest() {
    let tmp = Scratch::new("envelope-cost");
    let path = tmp.0.join("app.contract");
    let mut growth = Vec::new();
    for size in [1, 20] {
        let mut source = String::new();
        for i in 0..size {
            fs::write(
                tmp.0.join(format!("child{i}.contract")),
                format!("component Child{i}\n  view\n    column\n"),
            )
            .unwrap();
        }
        source.push_str(
            "component App\n  state flag = true\n  view\n    column gap=(flag ? 0 : 12)\n",
        );
        for i in 0..size {
            source.push_str(&format!("      Child{i}()\n"));
        }
        for i in 0..size {
            source.push_str(&format!("use Child{i} from \"./child{i}.contract\"\n"));
        }
        fs::write(&path, source).unwrap();
        let (plan, map, selection, payload) = capture(&path);
        let locations = map.development_table(&plan.encode(), &tmp.0).unwrap();
        let delta = selection.len() - locations.len();
        growth.push(delta);
        let digests = payload["inputs"].as_array().unwrap().len();
        assert_eq!(digests, 1, "{size} unrelated files");
        println!(
            "{size} unrelated files, {} location bytes, {} envelope bytes, {delta} extra, {digests} digests",
            locations.len(),
            selection.len(),
        );
    }
    assert!(
        growth.iter().all(|&bytes| bytes <= 512),
        "one arm exceeded the envelope overhead bound: {growth:?}"
    );
    assert_eq!(
        growth[0], growth[1],
        "unrelated source files grew the selection envelope"
    );
}

fn condition_record(fixture: &str, condition: &str) -> (String, Json) {
    let tmp = Scratch::new(fixture);
    let path = tmp.0.join("app.contract");
    let source = format!(
        "component App\n  state flag = true\n  view\n    column gap=({condition} ? 0 : 12)\n"
    );
    fs::write(&path, &source).unwrap();
    let (_, _, _, payload) = capture(&path);
    let rows = payload["attribute_rows"].as_object().unwrap();
    assert_eq!(rows.len(), 1);
    let arm = &rows.values().next().unwrap()["arms"][0];
    assert_eq!(arm["attribute"], "gap");
    (source, arm["conditions"][0].clone())
}

#[test]
fn condition_range_includes_the_closing_parenthesis() {
    let (source, condition) = condition_record("condition-range", "!(flag)");
    let [start, end] = serde_json::from_value::<[usize; 2]>(condition["range"].clone()).unwrap();
    assert_eq!(
        &source[start..end],
        "!(flag)",
        "condition range must include the closing parenthesis"
    );
}

#[test]
fn condition_lists_exactly_its_two_leaves() {
    let (_, condition) = condition_record("condition-leaves", "flag");
    assert_eq!(
        condition["leaves"],
        json!([0, 1]),
        "condition must list exactly its two leaves"
    );
}

#[test]
fn component_copies_report_the_guard_in_the_declaring_file() {
    let tmp = Scratch::new("component-guard");
    let path = tmp.0.join("app.contract");
    let child =
        "component Panel:\n  props:\n    flag: bool\n  view:\n    column gap=(!(flag) ? 0 : 12)\n";
    fs::write(tmp.0.join("panel.contract"), child).unwrap();
    fs::write(
        &path,
        "use Panel from \"./panel.contract\"\ncomponent App\n  state show = true\n  view\n    column\n      Panel(flag=show)\n      Panel(flag=show)\n",
    )
    .unwrap();

    let (_, _, _, payload) = capture(&path);
    let rows = payload["attribute_rows"].as_object().unwrap();
    assert_eq!(rows.len(), 1);
    for row in rows.values() {
        let arm = &row["arms"][0];
        assert_eq!(arm["file"], "panel.contract");
        let [start, end] =
            serde_json::from_value::<[usize; 2]>(arm["conditions"][0]["range"].clone()).unwrap();
        assert_eq!(&child[start..end], "!(flag)");
    }
}

#[test]
fn mapped_class_conditions_keep_the_authored_guard() {
    let tmp = Scratch::new("mapped-class-guard");
    let path = tmp.0.join("app.contract");
    let source = "style A:\n  gap=3\nstyle B:\n  gap=4\ncomponent App:\n  state flag = true\n  view:\n    column class=(!(flag) ? A : B)\n";
    fs::write(&path, source).unwrap();
    let (plan, map) = contract::compile_path_mapped(&path).unwrap();
    assert_eq!(
        plan.encode(),
        contract::compile_path(&path).unwrap().encode()
    );
    let table = map.selection_table(&plan.encode(), &tmp.0).unwrap();
    let start = 40 + u32::from_le_bytes(table[36..40].try_into().unwrap()) as usize;
    let payload: Json = serde_json::from_slice(&table[start..table.len() - 32]).unwrap();
    let rows = payload["rows"].as_object().unwrap();
    assert_eq!(rows.len(), 2);
    for row in rows.values() {
        let range = &row["inputs"][0]["range"];
        let start = range["start"].as_u64().unwrap() as usize;
        let end = range["end"].as_u64().unwrap() as usize;
        assert_eq!(&source[start..end], "!(flag)");
    }
}

#[test]
fn style_candidates_keep_byte_offsets_through_unicode_and_crlf() {
    let scratch = Scratch::new("style-ranges");
    let path = scratch.0.join("app.contract");
    const SOURCE: &str = "component App\n  state busy = true\n  view\n    column\n      text \"Café 🍎\"\n      button \"Pick\" appearance=\"none\" disabled=busy\n        :disabled\n          opacity=0.5";
    for source in [SOURCE.to_owned(), SOURCE.replace('\n', "\r\n")] {
        fs::write(&path, &source).unwrap();
        let (_, _, _, table) = capture(&path);
        let row = table["rows"].as_object().unwrap().values().next().unwrap();
        let candidates = row["candidates"].as_array().unwrap();
        let at = candidates.iter().find(|at| at["line"] == 8).unwrap();
        assert_eq!(at["start"], source.find("opacity=0.5").unwrap());
        assert_eq!(at["end"], source.len());
    }
}
