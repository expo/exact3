use super::{compile, lower};
use exact_kernel_style::StyleId;
use exact_plan::{BindingKind, Opcode, Plan};

/// Every press scale row the plan writes, as the number its code pushes.
fn press_scales(plan: &Plan) -> Vec<f64> {
    (plan.nodes.iter())
        .flat_map(|n| n.bindings.iter())
        .map(|id| plan.binding(id))
        .filter(|b| b.kind == BindingKind::Style && b.id == StyleId::PressScale as u16)
        .map(|b| {
            let code = plan.code(b.expr);
            assert_eq!(code.first(), Some(&(Opcode::Number as u8)), "{code:?}");
            f64::from_le_bytes(code[1..9].try_into().unwrap())
        })
        .collect()
}

/// A box button whose rows are `rows`, its label after them.
fn button(rows: &str) -> String {
    format!("button appearance=\"none\"{rows}\n      text \"b\"")
}

fn pressy(rows: &str) -> String {
    format!(
        "style Pressy\n  :hover\n    background-color=\"#eeeeee\"\n  :active\n    scale=0.9\n\ncomponent App\n  view\n    {}\n",
        button(rows)
    )
}

/// Of one `:active` row written twice the later holds: a node's own over its
/// class's, written before or after its other rows, and of the node's own
/// two parts the second, another row between them.
#[test]
fn a_nodes_own_active_scale_holds_over_its_class_and_its_earlier_own() {
    for mapped in [false, true] {
        let held = |source: &str| {
            let plan = compile(source, mapped).unwrap_or_else(|e| panic!("{source}: {e:?}"));
            press_scales(&plan)
        };
        for rows in [
            " class=Pressy width=100\n      :active\n        scale=0.5",
            " class=Pressy\n      :active\n        scale=0.5\n      width=100",
        ] {
            assert_eq!(held(&pressy(rows)), [0.5], "{rows}");
        }
        // The class's holds where the node writes none: the check reads the
        // row, not a constant. It lowers after the node's own rows, as a
        // class's press row does: a class's part is never the node's own.
        let plan = compile(&pressy(" class=Pressy width=100"), mapped).unwrap();
        assert_eq!(press_scales(&plan), [0.9]);
        let at = |id: StyleId| {
            let node = (plan.nodes.iter())
                .find(|n| n.bindings.iter().any(|b| plan.binding(b).id == id as u16))
                .expect("the button");
            (node.bindings.iter())
                .position(|b| {
                    let b = plan.binding(b);
                    b.kind == BindingKind::Style && b.id == id as u16
                })
                .unwrap()
        };
        assert!(at(StyleId::Width) < at(StyleId::PressScale));
        // Source writes one `:active` part a node; a tree that carries two
        // (another row between them) lowers the later.
        let twice = format!(
            "component App\n  view\n    {}\n",
            button("\n      :active\n        scale=0.8\n      :active\n        scale=0.5")
        );
        let Err(e) = contract_syntax::parse(&twice) else {
            panic!("two `:active` parts parsed");
        };
        assert!(e.message.contains("a second `:active`"), "{e:?}");
        for (rows, last, want) in [
            (
                "\n      :active\n        scale=0.8\n      width=100",
                0.5,
                0.5,
            ),
            (
                "\n      :active\n        scale=0.8\n      width=100\n      height=40",
                0.5,
                0.5,
            ),
            (
                "\n      :active\n        scale=0.5\n      width=100",
                0.8,
                0.8,
            ),
        ] {
            let source = format!("component App\n  view\n    {}\n", button(rows));
            let mut file = contract_syntax::parse(&source).unwrap();
            let contract_syntax::Node::Element { attrs, .. } = &mut file.components[0].view[0]
            else {
                panic!("{source}: the button");
            };
            let mut again = (attrs.iter())
                .find(|a| a.name == ":active scale")
                .expect("the written part")
                .clone();
            again.value = contract_syntax::Expr::Number(last, again.span);
            // Between the rows, then after them.
            for at in [attrs.len() - 1, attrs.len()] {
                let mut file = file.clone();
                let contract_syntax::Node::Element { attrs, .. } = &mut file.components[0].view[0]
                else {
                    unreachable!();
                };
                attrs.insert(at, again.clone());
                let plan = lowered(&file, mapped).unwrap_or_else(|e| panic!("{e:?}"));
                assert_eq!(press_scales(&plan), [want], "{rows} at {at}");
            }
        }
    }
}

fn lowered(
    file: &contract_syntax::File,
    mapped: bool,
) -> Result<Plan, Vec<contract_lower::LowerError>> {
    let checked =
        contract_types::check_all(file, mapped, contract_lower::tags::style, None).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    contract_lower::lower_all(
        &checked,
        &analysis,
        None,
        mapped,
        contract_lower::Profile::Web,
        None,
    )
    .map(|(plan, _)| plan)
}

/// Beside a `:hover` or `:focus-visible` `scale`, `:active`'s is held over
/// the look's too, which the page eases on the press's progress, whatever
/// the factor: a held scale equal to the node's own (a factor of 1) and a
/// computed target over a base of 1 lower as over no look.
#[test]
fn an_active_scale_beside_a_look_scale_lowers_as_without_one() {
    for mapped in [false, true] {
        for look in [":hover", ":focus-visible"] {
            for (own, active, factor) in [
                (" scale=2", "0.5", 0.25),
                (" scale=2", "2", 1.0),
                ("", "1", 1.0),
            ] {
                let rows = format!(
                    "{own}\n      {look}\n        scale=3\n      :active\n        scale={active}"
                );
                let plan = lower(&button(&rows), mapped).unwrap_or_else(|e| panic!("{e:?}"));
                assert_eq!(press_scales(&plan), [factor], "{look} {own} {active}");
            }
            for active in ["(on ? 0.5 : 1)", "(on ? 0.5 : 0.75)"] {
                let rows = format!(
                    "\n      {look}\n        scale=3\n      :active\n        scale={active}"
                );
                let source = format!(
                    "component App\n  state on = true\n  view\n    {}\n",
                    button(&rows)
                );
                compile(&source, mapped).unwrap_or_else(|e| panic!("{active}: {e:?}"));
            }
        }
        // A class's look counts as the node's own does.
        let classed = format!(
            "style Grow\n  :hover\n    scale=3\n\ncomponent App\n  state on = true\n  view\n    {}\n",
            button(" class=Grow\n      :active\n        scale=(on ? 0.5 : 1)")
        );
        compile(&classed, mapped).unwrap_or_else(|e| panic!("{e:?}"));
    }
}
