//! The styled plan: a press changes the declared dimensions, font, border, shadow, tint
//! and background of a sibling of the list, and the fresh session boots the box at its
//! final source value rather than replaying any restyle.
use super::*;

/// The rows plan with the restyled box and keyed text.
pub(super) fn source(rows: &str) -> String {
    replaced(
        rows,
        &[
            (
                "      text `${item.title} ${count}`",
                "      text `${item.title} ${count}` color=(count == 0 ? \"light-dark(#335577, #aabbcc)\" : \"LinkText\")",
            ),
            (
                "  action refresh:\n",
                "  state wide = false\n  action relabel:\n    wide = !wide\n  action refresh:\n",
            ),
            (
                "      button press=refresh",
                "      view width=(wide ? 96 : 64) height=\"2.5em\" font-size=(wide ? 18 : 16) padding=6 border-left-style=(wide ? \"solid\" : \"none\") border-left-width=(wide ? 3 : 1) border-left-color=(wide ? \"CanvasText\" : \"#112233\") box-shadow=(wide ? \"1px 2px 4px red\" : \"none\") font-style=(wide ? \"italic\" : \"normal\") line-height=(wide ? 1.5 : 2) border-top-right-radius=\"25%\" -exact-tint-color=(wide ? \"#acf\" : \"currentcolor\") background-color=(wide ? \"#ace\" : \"transparent\") box-sizing=(wide ? \"border-box\" : \"content-box\") testId=\"box\"\n      button press=relabel testId=\"relabel\":\n        text \"Resize\"\n      button press=refresh",
            ),
        ],
    )
}

/// The plan with the box's state initialised wide, the source a fresh session boots after
/// an odd number of relabels.
pub(super) fn wide_start(plan: &Plan) -> Plan {
    let mut cold = plan.clone();
    let i = cold
        .slots
        .iter()
        .position(|s| cold.str(s.name) == "wide")
        .unwrap();
    let mut expr = exact_plan::asm::Asm::new();
    expr.bool(true);
    let bytes = expr.finish();
    cold.slots[i].init = exact_plan::Code {
        offset: cold.code.len() as u32,
        len: bytes.len() as u32,
    };
    cold.code.to_mut().extend(bytes);
    cold
}
