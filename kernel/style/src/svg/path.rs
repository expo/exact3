//! SVG path parser re-exported from `exact-svg-parse` (P11, LLP 1221.000 D2.1).

pub use exact_svg_parse::path::{
    parse_d, parse_d_authored, parse_d_commands, parse_d_whole, parse_points, Path, Seg,
};

/// `d` as the motion engine moves it (LLP 1055.000 D15): each authored
/// command made absolute, its kind kept, so two paths interpolate exactly
/// when Chrome's do. `None` for data with an error, which does not move.
pub fn parse_d_motion(d: &str) -> Option<exact_motion::PathValue> {
    let commands = parse_d_authored(d)?
        .into_iter()
        .map(|cmd| exact_motion::PathCommand {
            verb: cmd.verb,
            args: cmd.args,
        })
        .collect();
    Some(exact_motion::PathValue(commands))
}
