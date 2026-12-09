//! Copy the kernel schema's named text styles, each at every body size the schema gives,
//! and its per-column font rows.
use exact_schema::metrics;
use std::{env, fmt::Write, fs, path::PathBuf};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(exact_typography)");
    println!("cargo:rustc-check-cfg=cfg(exact_tier2_text)");
    // The names are apart from the rows: a product's literals are read by name, and only
    // a product whose plan names a style links the rows.
    let bodies = exact_schema::TEXT_STYLE_BODIES;
    let mut out = String::from("const NAMES: &[(&str, &str)] = &[\n");
    for row in exact_schema::TEXT_STYLES {
        writeln!(out, "({:?}, {:?}),", row.name, row.alias).unwrap();
    }
    write!(
        out,
        "];\nconst BODY_COUNT: usize = {};\nstatic BODIES: [f32; BODY_COUNT] = {bodies:?};\nstatic ROWS: [Row; {}] = [\n",
        bodies.len(),
        exact_schema::TEXT_STYLES.len()
    )
    .unwrap();
    for row in exact_schema::TEXT_STYLES {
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
        exact_schema::MetricValue::Number(v) => v as u16,
        exact_schema::MetricValue::Text("unset") => 0,
        _ => panic!("heading weight must be numeric or unset"),
    });
    writeln!(out, "{weights:?};").unwrap();
    let (w, h) = metrics::BUTTON_DEFAULT_SIZE;
    writeln!(
        out,
        "pub(crate) const BUTTON_SIZE: [i32; 2] = [{}, {}];",
        (w * 64.) as i32,
        (h * 64.) as i32
    )
    .unwrap();
    // The light and dark colour of each inset side, top first, as the kernel paints it:
    // the core writes no border colour, so an inset side is shaded from the same grey.
    let shadowed = (
        metrics::INSET_DEFAULT_SHADOWED_RGBA,
        metrics::INSET_DEFAULT_SHADOWED_RGBA,
    );
    let lit = (metrics::INSET_CURRENT_RGBA, metrics::INSET_CURRENT_RGBA);
    let shades = [shadowed, lit, lit, shadowed];
    writeln!(
        out,
        "pub(crate) const INSET_SHADES: [(u32, u32); 4] = {shades:?};"
    )
    .unwrap();
    let dest = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(dest.join("fonts.rs"), out).unwrap();
}
