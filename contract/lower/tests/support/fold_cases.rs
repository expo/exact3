pub fn families() -> Vec<(String, usize, Vec<String>)> {
    let mut families = Vec::new();
    let numbers = ["-2", "-0", "0", "2", "10", "0.5"];
    for op in ["==", "!=", "<", "<=", ">", ">=", "+", "-", "*", "/", "%"] {
        let mut cases = Vec::new();
        for a in numbers {
            for b in numbers {
                let expression = format!("({a}) {op} ({b})");
                cases.push(if matches!(op, "+" | "-" | "*" | "/" | "%") {
                    format!("({expression}) == 0")
                } else {
                    expression
                });
            }
        }
        families.push((format!("numeric {op}"), 36, cases));
    }
    for op in ["==", "!=", "+"] {
        let mut cases = Vec::new();
        for a in ["\"\"", "\"a\"", "\"b\"", "\"é\""] {
            for b in ["\"\"", "\"a\"", "\"b\"", "\"é\""] {
                cases.push(if op == "+" {
                    format!("({a} + {b}) == \"a\"")
                } else {
                    format!("{a} {op} {b}")
                });
            }
        }
        families.push((format!("string {op}"), 16, cases));
    }
    for op in ["==", "!=", "&&", "||", "!", "ternary"] {
        let mut cases = Vec::new();
        for a in ["true", "false"] {
            for b in ["true", "false"] {
                cases.push(match op {
                    "!" => format!("!{a} == {b}"),
                    "ternary" => format!("({a} ? 1 : 2) == ({b} ? 1 : 2)"),
                    _ => format!("{a} {op} {b}"),
                });
            }
        }
        families.push((format!("boolean {op}"), 4, cases));
    }
    families.push((
        "numeric negation".into(),
        6,
        numbers.map(|n| format!("-({n}) < 0")).into(),
    ));
    families.push((
        "numeric call".into(),
        6,
        numbers
            .map(|n| format!("double({n}) == ({n}) + ({n})"))
            .into(),
    ));
    families.push((
        "numeric template".into(),
        6,
        numbers.map(|n| format!("`${{{n}}}` == \"2\"")).into(),
    ));
    families
}
