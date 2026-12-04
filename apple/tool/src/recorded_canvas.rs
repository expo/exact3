//! Lower a recorded Canvas 2D list into typed commands for the selected UIKit renderer.
use exact_canvas::list::{Op, Record};

#[allow(dead_code)]
#[path = "../../canvas/commands.rs"]
pub(crate) mod replay;

/// Refuse a malformed or unsupported list before generating Swift commands.
pub fn commands(bytes: &[u8]) -> Result<Vec<String>, String> {
    replay::records(bytes)?.into_iter().map(command).collect()
}

fn command(record: Record<'_>) -> Result<String, String> {
    use Op::*;
    let op = record.op;
    replay::validate(&record)?;
    let at = |i| format!("{:?}", record.at(i));
    let point = |i| format!("CGPoint(x: {}, y: {})", at(i), at(i + 1));
    let rect = || {
        format!(
            "CGRect(x: {}, y: {}, width: {}, height: {})",
            at(0),
            at(1),
            at(2),
            at(3)
        )
    };
    let text = match op {
        SetTransform => {
            let [a, b, c, d, x, y] = std::array::from_fn(|index| record.at(index));
            format!(".setTransform(CGAffineTransform(a: {a:?}, b: {b:?}, c: {c:?}, d: {d:?}, tx: {x:?}, ty: {y:?}))")
        }
        FillColor | StrokeColor => {
            let [r, g, b, a] = std::array::from_fn(|index| record.at(index));
            let method = if op == FillColor {
                "fillColor"
            } else {
                "strokeColor"
            };
            let (r, g, b) = (r / 255.0, g / 255.0, b / 255.0);
            format!(".{method}(CGColor(srgbRed: {r:?}, green: {g:?}, blue: {b:?}, alpha: {a:?}))")
        }
        LineWidth => format!(".lineWidth({})", at(0)),
        BeginPath => ".beginPath".into(),
        MoveTo => format!(".move({})", point(0)),
        LineTo => format!(".line({})", point(0)),
        QuadTo => format!(".quad(control: {}, end: {})", point(0), point(2)),
        CubicTo => format!(
            ".cubic(first: {}, second: {}, end: {})",
            point(0),
            point(2),
            point(4)
        ),
        ClosePath => ".closePath".into(),
        Fill if record.at(0) == 0.0 => ".fill(.winding)".into(),
        Fill => ".fill(.evenOdd)".into(),
        Stroke => ".stroke".into(),
        FillRect => format!(".fillRect({})", rect()),
        StrokeRect => format!(".strokeRect({})", rect()),
        ClearRect => format!(".clearRect({})", rect()),
        _ => unreachable!("format only validated UIKit replay commands"),
    };
    Ok(text)
}

/// The ordinary scene publisher cannot yet supply a drawing for these nodes.
pub fn check_plan(plan: &exact_plan::Plan) -> Result<(), String> {
    check_plan_with_worlds(plan, &std::collections::BTreeMap::new())
}

/// Exempts Canvas surfaces backed by declared 3D Metal worlds in `app.json` `"worlds"`.
pub fn check_plan_with_worlds(
    plan: &exact_plan::Plan,
    worlds: &std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    if exact_scene::Kind::Canvas.presented(exact_scene::Host::Uikit) {
        return Ok(());
    }
    let refusals = plan
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| node.node_type == exact_kernel::NodeType::Canvas as u8)
        .filter_map(|(site, node)| match node.surface {
            Some(surface) => {
                let name = plan.str(plan.surface(surface).name);
                if worlds.contains_key(name) {
                    None
                } else {
                    Some(format!("surface `{name}` on plan node {site}"))
                }
            }
            None => Some(format!("without a surface on plan node {site}")),
        })
        .collect::<Vec<_>>();
    if refusals.is_empty() {
        return Ok(());
    }
    Err(format!(
        "UIKit cannot present Canvas {}. Remove these nodes or use a host that presents their surfaces.",
        refusals.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn check_plan_with_worlds_exempts_declared_world_surfaces_only() {
        let source =
            "component App\n  view\n    canvas surface=world() width=\"100%\" height=\"100%\"\n";
        let plan = contract::compile(source).expect("compile world plan");
        assert!(
            check_plan(&plan).is_err(),
            "undeclared world canvas must still be refused"
        );
        let mut declared = BTreeMap::new();
        declared.insert("world".to_string(), "exact-game-spectacle".to_string());
        assert!(
            check_plan_with_worlds(&plan, &declared).is_ok(),
            "declared world surface must be accepted"
        );
        let mut other = BTreeMap::new();
        other.insert("other".to_string(), "exact-game-spectacle".to_string());
        assert!(
            check_plan_with_worlds(&plan, &other).is_err(),
            "canvas surface absent from worlds map must still be refused"
        );
    }
}
