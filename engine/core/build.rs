//! Copy the style schema's named text styles, each at every body size the schema gives,
//! and its per-column font rows (LLP 1210.000 D1: zero `exact-kernel` build dependency).
use exact_style_api::{inset_color, metrics, MetricValue, TEXT_STYLES, TEXT_STYLE_BODIES};
use std::{env, fmt::Write, fs, path::PathBuf};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(exact_typography)");
    // The names are apart from the rows: a product's literals are read by name, and only
    // a product whose plan names a style links the rows.
    let bodies = TEXT_STYLE_BODIES;
    let mut out = String::from("const NAMES: &[(&str, &str)] = &[\n");
    for row in TEXT_STYLES {
        writeln!(out, "({:?}, {:?}),", row.name, row.alias).unwrap();
    }
    write!(
        out,
        "];\nconst BODY_COUNT: usize = {};\nstatic BODIES: [f32; BODY_COUNT] = {bodies:?};\nstatic ROWS: [Row; {}] = [\n",
        bodies.len(),
        TEXT_STYLES.len()
    )
    .unwrap();
    for row in TEXT_STYLES {
        let leading = row.leadings.map(|v| v.unwrap_or(0.).to_bits());
        writeln!(
            out,
            "Row {{ sizes: {:?}, weights: {:?}, leading: {:?} }},",
            row.sizes, row.weights, leading
        )
        .unwrap();
    }
    out.push_str("];\nconst HEADING: [u16; 4] = ");
    use metrics::Column::*;
    let metric = metrics::named("-exact-heading-title-weight").unwrap();
    let weights = [Web, Ios, Mac, Neutral].map(|column| match metrics::value(metric, column) {
        MetricValue::Number(v) => v as u16,
        MetricValue::Text("unset") => 0,
        _ => panic!("heading weight must be numeric or unset"),
    });
    writeln!(out, "{weights:?};").unwrap();
    // UIKit's medium button, rounded (64 x 34 pt default until host reports).
    let (w, h) = (64.0_f32, 34.0_f32);
    writeln!(
        out,
        "pub(crate) const BUTTON_SIZE: [i32; 2] = [{}, {}];",
        (w * 64.) as i32,
        (h * 64.) as i32
    )
    .unwrap();
    // The light and dark colour of each inset side, top first: the core writes no
    // border colour, so an inset side is shaded from the UA base grey.
    let shades = [true, false, false, true].map(|shadowed| {
        let c = inset_color(None, shadowed);
        (c.0, c.0)
    });
    writeln!(
        out,
        "pub(crate) const INSET_SHADES: [(u32, u32); 4] = {shades:?};"
    )
    .unwrap();
    let dest = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(dest.join("fonts.rs"), out).unwrap();
}
