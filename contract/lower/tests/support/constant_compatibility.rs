#[path = "fold_cases.rs"]
mod fold_cases;
#[path = "main_constant.rs"]
mod main_constant;

#[test]
fn constant_matches_the_keyframe_oracle() {
    let functions = "fn double(x: number) -> number = x + x\n\
                     fn twice(x: string) -> string = x + x\n\
                     fn opacityFor(x: string) -> number = x != \"\" ? 1 : 0\n\
                     fn fade(b: bool) -> number = b ? 1 : 0\n";
    let mut cases = Vec::new();
    for expression in fold_cases::families()
        .into_iter()
        .flat_map(|(_, _, cases)| cases)
    {
        cases.push(expression.clone());
        cases.push(format!("fade({expression})"));
        cases.push(format!("`alpha ${{{expression}}}`"));
        cases.push(format!("({expression}) ? double(2) : 3"));
    }
    let mut doubled = "\"x\"".to_owned();
    for _ in 0..=16 {
        cases.push(format!("opacityFor({doubled})"));
        doubled = format!("twice({doubled})");
    }
    cases.extend(["fade(true || 123)".into(), "fade(false && 123)".into()]);
    assert!(cases.len() >= 1_960, "generated only {} cases", cases.len());
    let mut mismatches = Vec::new();
    for expression in &cases {
        let source = format!("{functions}keyframes probe\n  to opacity=probe({expression})\n");
        let file = contract_syntax::parse(&source).unwrap_or_else(|e| panic!("{source}: {e:?}"));
        let contract_syntax::Expr::Call(_, args, _) = &file.keyframes[0].frames[0].attrs[0].value
        else {
            panic!("expected keyframe call");
        };
        let value = &args[0];
        let actual = super::constant(value, &file.fns);
        let expected = main_constant::constant(value, &file.fns);
        if actual != expected {
            mismatches.push((expression, actual, expected));
        }
    }
    eprintln!(
        "constant oracle: {} cases, {} mismatches",
        cases.len(),
        mismatches.len()
    );
    assert!(mismatches.is_empty(), "{mismatches:?}");
}
