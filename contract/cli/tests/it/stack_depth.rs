//! Depth regressions on small debug threads and a manual pass-by-pass probe.

fn nested_view_source(sites: usize) -> String {
    let mut source = String::from("component App\n  view\n");
    for level in 0..sites {
        source.push_str(&" ".repeat(4 + level * 2));
        source.push_str("column\n");
    }
    source
}

fn nested_branch_source(branches: usize, kind: &str, wrapped: bool) -> String {
    let mut source = String::from("component App\n  view\n");
    if wrapped {
        source.push_str("    column\n");
    }
    let base = if wrapped { 6 } else { 4 };
    for level in 0..branches {
        let indent = " ".repeat(base + level * if kind == "match" { 4 } else { 2 });
        if kind == "match" {
            source.push_str(&format!("{indent}match some(1)\n{indent}  case some(x)\n"));
        } else {
            source.push_str(&format!("{indent}if true\n"));
        }
    }
    source.push_str(&" ".repeat(base + branches * if kind == "match" { 4 } else { 2 }));
    source.push_str("text \"leaf\"\n");
    if kind == "match" {
        for level in (0..branches).rev() {
            let indent = " ".repeat(base + level * 4);
            source.push_str(&format!(
                "{indent}  case none\n{indent}    text \"other\"\n"
            ));
        }
    }
    source
}

fn nested_button_source(buttons: usize) -> String {
    let mut source = String::from("component App\n  view\n");
    for level in 0..buttons {
        source.push_str(&" ".repeat(4 + level * 2));
        source.push_str("button \"ok\"\n");
    }
    source
}

fn deep_component_source() -> String {
    let mut source = nested_view_source(254);
    source.push_str(&" ".repeat(4 + 254 * 2));
    source.push_str("Child()\ncomponent Child\n  view\n");
    for level in 0..255 {
        source.push_str(&" ".repeat(4 + level * 2));
        source.push_str("column\n");
    }
    source.push_str(&" ".repeat(4 + 255 * 2));
    source.push_str("text \"leaf\"\n");
    source
}

fn deep_slot_fill_source() -> String {
    let mut source = nested_view_source(254);
    source.push_str(&" ".repeat(4 + 254 * 2));
    source.push_str("Child()\ncomponent Child\n  view\n    Frame()\n");
    for level in 0..254 {
        source.push_str(&" ".repeat(6 + level * 2));
        source.push_str("column\n");
    }
    source.push_str(&" ".repeat(6 + 254 * 2));
    source.push_str("text \"leaf\"\n");
    source.push_str("component Frame\n  slot\n  view\n    column\n      children\n");
    source
}

fn deep_forwarded_slot_fill_source() -> String {
    deep_slot_fill_source().replace(
        "component Frame\n  slot\n  view\n    column\n      children\n",
        "component Frame\n  slot\n  view\n    Pass()\n      children\ncomponent Pass\n  slot\n  view\n    children\n",
    )
}

fn component_chain_source(components: usize, sites_each: usize) -> String {
    let mut source = String::new();
    for component in 0..components {
        let name = if component == 0 {
            "App".to_owned()
        } else {
            format!("C{component}")
        };
        source.push_str(&format!("component {name}\n  view\n"));
        for level in 0..sites_each {
            source.push_str(&" ".repeat(4 + level * 2));
            source.push_str("column\n");
        }
        source.push_str(&" ".repeat(4 + sites_each * 2));
        if component + 1 == components {
            source.push_str("text \"leaf\"\n");
        } else {
            source.push_str(&format!("C{}()\n", component + 1));
        }
    }
    source
}

fn assert_small_stack(cases: Vec<(String, Option<&'static str>)>) {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            for (source, refused) in cases {
                match (contract::compile(&source), refused) {
                    (Ok(_), None) => {}
                    (Err(error), Some(id)) => assert_eq!(error.id, id, "{error}"),
                    (result, expected) => {
                        panic!("expected {expected:?}, got {:?}", result.map(|_| ()))
                    }
                }
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn deep_columns_fit_a_small_stack() {
    assert_small_stack(vec![
        (nested_view_source(256), None),
        (nested_view_source(257), Some("syntax-view-depth")),
    ]);
}

/// The lexer finds a template's end before the parser counts its depth, so
/// its scan must not take a native frame for each level of nesting.
#[test]
fn deep_templates_fit_a_small_stack() {
    let nested = |levels: usize| {
        let mut e = "\"x\"".to_owned();
        for _ in 0..levels {
            e = format!("`${{{e}}}`");
        }
        format!("component App\n  view\n    text {e}\n")
    };
    // Escaped backticks and `${`, and braces in a string, close nothing.
    let escapes = "component App\n  state n = 1\n  view\n    text `a \\` \\${ ${`b ${\"}{\" + `${n}`} \\${`} c`\n";
    assert_small_stack(vec![
        (nested(8), None),
        (escapes.to_owned(), None),
        (nested(64), Some("syntax-expression-depth")),
        (nested(100_000), Some("syntax-expression-depth")),
    ]);
}

#[test]
fn deep_matches_fit_a_small_stack() {
    assert_small_stack(vec![
        (nested_branch_source(254, "match", true), None),
        (
            nested_branch_source(255, "match", true),
            Some("syntax-view-depth"),
        ),
    ]);
}

#[test]
fn deep_whens_fit_a_small_stack() {
    assert_small_stack(vec![
        (nested_branch_source(254, "when", true), None),
        (
            nested_branch_source(255, "when", true),
            Some("syntax-view-depth"),
        ),
    ]);
}

#[test]
fn implicit_button_text_uses_a_site() {
    assert_small_stack(vec![
        (nested_button_source(255), None),
        (nested_button_source(256), Some("syntax-view-depth")),
    ]);
}

#[test]
fn component_uses_fit_a_small_stack() {
    assert_small_stack(vec![
        (component_chain_source(8, 15), None),
        (deep_component_source(), Some("syntax-inline-depth")),
        (deep_slot_fill_source(), Some("syntax-inline-depth")),
        (
            deep_forwarded_slot_fill_source(),
            Some("syntax-inline-depth"),
        ),
        (component_chain_source(17, 15), None),
        (component_chain_source(40, 60), Some("syntax-inline-depth")),
    ]);
}

/// A child's state that starts from a prop carrying the last of 3,000 root
/// derive aliases, beside a request its region's owner asks: the check that
/// the state does not start from that request walks the chain without a
/// native frame per alias. A frame per alias overflowed 1 MiB at this
/// length; the walk fits 256 KiB, so 512 KiB refuses the recursion.
#[test]
fn a_long_alias_chain_into_a_childs_state_fits_a_small_stack() {
    let mut source = String::from("component App\n  state base = \"a\"\n  derive d0 = base\n");
    for i in 1..3000 {
        source.push_str(&format!("  derive d{i} = d{}\n", i - 1));
    }
    source.push_str("  view\n    column\n      Row(v=d2999)\n      Row(v=`${d2999}`)\n");
    source.push_str("component Row\n  props\n    v: string\n  resource s = s() as shape string\n  view\n    column\n      text s\n      Field(value=v)\n");
    source.push_str("component Field\n  props\n    value: string\n  state first = value\n  view\n    text first\n");
    std::thread::Builder::new()
        .stack_size(512 << 10)
        .spawn(move || contract::compile(&source).unwrap_or_else(|e| panic!("{e}")))
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn discarded_slot_fill_does_not_consume_expanded_site_depth() {
    let mut source = String::from(
        "component App\n  view\n    column\n      column\n        Child()\ncomponent Child\n  view\n    Discard()\n",
    );
    for level in 0..255 {
        source.push_str(&" ".repeat(6 + level * 2));
        source.push_str("column\n");
    }
    source.push_str("component Discard\n  slot\n  view\n    text \"ok\"\n");
    assert_small_stack(vec![(source, None)]);
}

#[test]
fn discarded_slot_fill_under_deep_callers_fits_a_small_stack() {
    let mut source = nested_view_source(255);
    source.push_str(&" ".repeat(4 + 255 * 2));
    source.push_str("P1()\n");
    for component in 1..=29 {
        source.push_str(&format!(
            "component P{component}\n  view\n    {}()\n",
            if component == 29 {
                "Host".to_owned()
            } else {
                format!("P{}", component + 1)
            }
        ));
    }
    source.push_str("component Host\n  view\n    Discard()\n");
    for level in 0..255 {
        source.push_str(&" ".repeat(6 + level * 2));
        source.push_str("column\n");
    }
    source.push_str("component Discard\n  slot\n  view\n    text \"ok\"\n");
    assert_small_stack(vec![(source, None)]);
}

#[test]
fn children_under_a_slotless_component_are_refused_before_they_are_copied() {
    let mut source = nested_view_source(255);
    source.push_str(&" ".repeat(4 + 255 * 2));
    source.push_str("P1()\n");
    for component in 1..=29 {
        source.push_str(&format!(
            "component P{component}\n  view\n    {}()\n",
            if component == 29 {
                "Host".to_owned()
            } else {
                format!("P{}", component + 1)
            }
        ));
    }
    source.push_str("component Host\n  view\n    Plain()\n");
    for level in 0..255 {
        source.push_str(&" ".repeat(6 + level * 2));
        source.push_str("column\n");
    }
    source.push_str("component Plain\n  view\n    text \"ok\"\n");
    assert_small_stack(vec![(source, Some("syntax-no-slot"))]);
}

#[test]
fn recursive_empty_slot_fills_are_bounded() {
    let mut source = String::from(
        "component App\n  view\n    Recursive()\ncomponent Recursive\n  slot\n  view\n",
    );
    for level in 0..128 {
        source.push_str(&" ".repeat(4 + level * 2));
        source.push_str("column\n");
    }
    let indent = " ".repeat(4 + 128 * 2);
    source.push_str(&format!("{indent}Recursive()\n{indent}Recursive()\n"));
    let started = std::time::Instant::now();
    assert_small_stack(vec![(source, Some("syntax-inline-depth"))]);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "empty recursive fills took {:?}",
        started.elapsed()
    );
}

// Run in a separate test process for each stack size: a stack overflow aborts
// the process, so a caller can binary-search the smallest passing size.
#[test]
#[ignore = "manual stack-depth probe"]
fn probe_view_pass_on_a_small_stack() {
    let Ok(pass) = std::env::var("EXACT_STACK_PASS") else {
        return;
    };
    let sites: usize = std::env::var("EXACT_STACK_DEPTH").unwrap().parse().unwrap();
    let stack_kib: usize =
        std::env::var("EXACT_STACK_KIB").map_or(2048, |value| value.parse().unwrap());
    let source = match std::env::var("EXACT_STACK_KIND").as_deref() {
        Ok("derive") => {
            let fixture = include_str!("../../../corpus/derive-form/depth.contract");
            assert!((1..=65).contains(&sites));
            if sites == 65 {
                fixture.to_owned()
            } else {
                let declarations = fixture.lines().take(4 + sites).collect::<Vec<_>>();
                format!(
                    "{}\n  view\n    text `${{d{}}}` testId=\"last\"\n",
                    declarations.join("\n"),
                    sites - 1
                )
            }
        }
        Ok("operator") => format!(
            "component App\n  state n = 1\n  derive d = {}\n  view\n    main\n      text `${{d}}` testId=\"out\"\n",
            vec!["n"; sites].join(" + ")
        ),
        Ok("match") => nested_branch_source(sites, "match", false),
        Ok("when") => nested_branch_source(sites, "when", false),
        Ok("slot") => deep_slot_fill_source(),
        _ => nested_view_source(sites),
    };
    std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(move || {
            let small = |f: &mut (dyn FnMut() + Send)| {
                std::thread::scope(|scope| {
                    std::thread::Builder::new()
                        .stack_size(stack_kib << 10)
                        .spawn_scoped(scope, f)
                        .unwrap()
                        .join()
                        .unwrap();
                });
            };
            if pass == "compile" {
                small(&mut || {
                    contract::compile(&source).unwrap();
                });
                return;
            }
            if pass == "parse" {
                small(&mut || {
                    contract_syntax::parse(&source).unwrap();
                });
                return;
            }
            let file = contract_syntax::parse(&source).unwrap();
            if pass == "inline" {
                small(&mut || {
                    contract_syntax::inline(&file).unwrap();
                });
                return;
            }
            if pass == "types" {
                small(&mut || {
                    contract_types::check_all(&file, false, contract_lower::tags::style, None)
                        .unwrap();
                });
                return;
            }
            let checked =
                contract_types::check_all(&file, false, contract_lower::tags::style, None).unwrap();
            if pass == "analyze" {
                small(&mut || {
                    contract_analyze::check_all(&checked).unwrap();
                });
                return;
            }
            let analysis = contract_analyze::check_all(&checked).unwrap();
            if pass == "lower" {
                small(&mut || {
                    contract_lower::lower_all(
                        &checked,
                        &analysis,
                        None,
                        false,
                        contract_lower::Profile::Web,
                        None,
                    )
                    .unwrap();
                });
                return;
            }
            if pass == "plan" {
                let plan = contract_lower::lower_all(
                    &checked,
                    &analysis,
                    None,
                    false,
                    contract_lower::Profile::Web,
                    None,
                )
                .unwrap()
                .0;
                small(&mut || {
                    exact_plan::builder::PlanBuilder::from_plan(plan.clone())
                        .finish()
                        .unwrap();
                });
                return;
            }
            panic!("unknown stack pass {pass}");
        })
        .unwrap()
        .join()
        .unwrap();
}

/// A component that uses itself, directly or through another, is refused at
/// the use, before expansion: two such uses doubled the expansion for 32
/// levels (gigabytes, never finishing). A component nested in its own slot's
/// fill is not recursion and compiles.
#[test]
fn a_component_that_uses_itself_is_refused_at_once() {
    let started = std::time::Instant::now();
    let twice = "component App\n  view\n    Tree(n=1)\n\ncomponent Tree\n  props\n    n: number\n  view\n    column\n      text `${n}`\n      Tree(n=n + 1)\n      Tree(n=n + 2)\n";
    let e = contract::compile(twice).expect_err("recursion is refused");
    assert_eq!(e.id, "syntax-inline-depth");
    assert!(e.message.contains("`Tree` uses itself"), "{}", e.message);
    let mutual = "component App\n  view\n    A()\n\ncomponent A\n  view\n    column\n      B()\n      B()\n\ncomponent B\n  view\n    column\n      A()\n      A()\n";
    let e = contract::compile(mutual).expect_err("a cycle is refused");
    assert!(
        e.message.contains("`A` uses itself (through `B`)"),
        "{}",
        e.message
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    let nested = "component App\n  view\n    Card()\n      Card()\n        text \"inner\"\n\ncomponent Card\n  slot\n  view\n    column\n      children\n";
    contract::compile(nested).expect("a component in its own fill is not recursion");
}

#[test]
fn child_derive_dags_and_long_derive_chains_fit_a_small_stack() {
    let mut conditional = String::from(
        "component App\n  view\n    Child(flag=true)\ncomponent Child\n  props\n    flag: bool\n  derive d0 = flag ? 1 : 0\n",
    );
    for i in 1..=25 {
        let p = i - 1;
        conditional.push_str(&format!(
            "  derive d{i} = (flag ? d{p} : 0) + (flag ? d{p} : 0)\n"
        ));
    }
    conditional.push_str("  view\n    text `${d25}`\n");

    let linear_child = |n: usize, reverse: bool| {
        let mut lines: Vec<String> = (0..n)
            .map(|i| {
                if i == 0 {
                    "  derive d0 = 1\n".to_owned()
                } else {
                    format!("  derive d{i} = d{} + 1\n", i - 1)
                }
            })
            .collect();
        if reverse {
            lines.reverse();
        }
        format!(
            "component App\n  view\n    Child()\ncomponent Child\n{}  view\n    text `${{d{}}}`\n",
            lines.concat(),
            n - 1
        )
    };
    let linear_root = |n: usize, reverse: bool| {
        let mut lines: Vec<String> = (0..n)
            .map(|i| {
                if i == 0 {
                    "  derive d0 = 1\n".to_owned()
                } else {
                    format!("  derive d{i} = d{} + 1\n", i - 1)
                }
            })
            .collect();
        if reverse {
            lines.reverse();
        }
        format!(
            "component App\n{}  view\n    text `${{d{}}}`\n",
            lines.concat(),
            n - 1
        )
    };
    let started = std::time::Instant::now();
    assert_small_stack(vec![
        (conditional, Some("syntax-derive-size")),
        (linear_child(3_000, false), Some("syntax-derive-depth")),
        (linear_child(3_000, true), Some("syntax-derive-depth")),
        (linear_root(3_000, false), None),
        (linear_root(3_000, true), None),
    ]);
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}

#[test]
fn deep_types_statements_and_test_json_fit_a_small_stack() {
    let deep_lists = format!(
        "type S = {{\n  x: string{},\n}}\ncomponent App\n  view\n    text \"x\"\n",
        "[]".repeat(20_000)
    );
    let deep_options = format!(
        "type S = {{\n  x: {}string{},\n}}\ncomponent App\n  view\n    text \"x\"\n",
        "option<".repeat(3_000),
        ">".repeat(3_000)
    );
    let deep_retired_lists = format!(
        "type S = {{\n  x: {}string{},\n}}\ncomponent App\n  view\n    text \"x\"\n",
        "list<".repeat(3_000),
        ">".repeat(3_000)
    );
    let combined_type = format!(
        "type S = {{\n  x: option<string{}>{},\n}}\ncomponent App\n  view\n    text \"x\"\n",
        "[]".repeat(65),
        "[]".repeat(65)
    );
    let else_if_chain = |branches: usize| {
        let mut s = String::from(
            "component App\n  state n = 0\n  action run\n    if n == 0\n      n = 1\n",
        );
        for i in 1..branches {
            s.push_str(&format!("    elif n == {i}\n      n = {}\n", i + 1));
        }
        s.push_str("  view\n    text `${n}`\n");
        s
    };
    let nested_ifs = |depth: usize| {
        let mut s = String::from("component App\n  state n = 0\n  action run\n");
        for level in 0..depth {
            s.push_str(&" ".repeat(4 + level * 2));
            s.push_str("if n >= 0\n");
        }
        s.push_str(&" ".repeat(4 + depth * 2));
        s.push_str("n = 1\n  view\n    text `${n}`\n");
        s
    };
    let nested_matches = |depth: usize| {
        let mut s = String::from("component App\n  state n = 0\n  action run\n");
        for level in 0..depth {
            let indent = " ".repeat(4 + level * 4);
            s.push_str(&format!("{indent}match some(1)\n{indent}  case some(v)\n"));
        }
        s.push_str(&" ".repeat(4 + depth * 4));
        s.push_str("n = 1\n");
        for level in (0..depth).rev() {
            let indent = " ".repeat(4 + level * 4);
            s.push_str(&format!("{indent}  case none\n{indent}    n = 0\n"));
        }
        s.push_str("  view\n    text `${n}`\n");
        s
    };
    let max_type_lists = format!(
        "type S = {{\n  x: string{},\n}}\ncomponent App\n  view\n    text \"x\"\n",
        "[]".repeat(128)
    );
    let over_type_lists = format!(
        "type S = {{\n  x: string{},\n}}\ncomponent App\n  view\n    text \"x\"\n",
        "[]".repeat(129)
    );
    assert_small_stack(vec![
        (max_type_lists, Some("type-too-deep")),
        (over_type_lists, Some("syntax-type-depth")),
        (deep_lists, Some("syntax-type-depth")),
        (deep_options, Some("syntax-type-depth")),
        (deep_retired_lists, Some("syntax-type-depth")),
        (combined_type, Some("syntax-type-depth")),
        (else_if_chain(63), None),
        (else_if_chain(64), Some("syntax-statement-depth")),
        (else_if_chain(3_000), Some("syntax-statement-depth")),
        (nested_ifs(63), None),
        (nested_ifs(64), Some("syntax-statement-depth")),
        (nested_ifs(3_000), Some("syntax-statement-depth")),
        (nested_matches(63), None),
        (nested_matches(64), Some("syntax-statement-depth")),
        (nested_matches(3_000), Some("syntax-statement-depth")),
    ]);

    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(|| {
            // A request's JSON body, in either step that carries one.
            let max_json = format!(
                "test \"max\"\n  request POST \"/x\" {}{}\n",
                "[".repeat(128),
                "]".repeat(128)
            );
            contract_syntax::parse(&max_json).unwrap();
            let over_json = format!(
                "test \"over\"\n  request POST \"/x\" {}{}\n",
                "[".repeat(129),
                "]".repeat(129)
            );
            assert_eq!(
                contract_syntax::parse(&over_json).unwrap_err().id,
                "syntax-json-depth"
            );
            let nested_json = format!("{}{}", "[".repeat(3_000), "]".repeat(3_000));
            for step in [
                format!("request POST \"/x\" {nested_json}"),
                format!("expect request POST \"https://x.test/x\" {nested_json}"),
            ] {
                let src = format!("test \"deep\"\n  {step}\n");
                let err = contract_syntax::parse(&src).unwrap_err();
                assert_eq!(err.id, "syntax-json-depth", "{err}");
            }
            let ok = "test \"nested\"\n  request POST \"/x\" [[1, 2], {\"a\": [true, null, -3]}]\n";
            let file = contract_syntax::parse(ok).unwrap();
            let contract_syntax::Step::Request { body, .. } = &file.tests[0].steps[0] else {
                panic!("expected Request");
            };
            assert_eq!(body.as_deref(), Some("[[1,2],{\"a\":[true,null,-3]}]"));
        })
        .unwrap()
        .join()
        .unwrap();
}
