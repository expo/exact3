//! Resolve the format-6 body size and per-column font rows from the kernel schema.
use exact_kernel::style::{metrics, relative};
use std::{env, fmt::Write, fs, path::PathBuf};

fn main() {
    let mut out = String::from("const STYLES: &[Named] = &[\n");
    for (id, row) in exact_kernel::TEXT_STYLES.iter().enumerate() {
        let size = relative::text_style_size(id as u8, 16.) * 64.;
        assert_eq!(size, (size as i32) as f32);
        let leading = row.leadings.map(|v| v.unwrap_or(0.).to_bits());
        writeln!(
            out,
            "Named {{ name: {:?}, alias: {:?}, size: {}, weights: {:?}, leading: {:?} }},",
            row.name, row.alias, size as i32, row.weights, leading
        )
        .unwrap();
    }
    out.push_str("];\nconst HEADING: [u16; 4] = ");
    use metrics::Column::*;
    let metric = metrics::named("-exact-heading-title-weight").unwrap();
    let weights = [Web, Ios, Mac, Neutral].map(|column| match metrics::value(metric, column) {
        exact_kernel::MetricValue::Number(v) => v as u16,
        exact_kernel::MetricValue::Text("unset") => 0,
        _ => panic!("heading weight must be numeric or unset"),
    });
    writeln!(out, "{weights:?};").unwrap();
    let (w, h) = exact_kernel::ControlKind::Button.default_size(16.);
    writeln!(
        out,
        "pub(crate) const BUTTON_SIZE: [i32; 2] = [{}, {}];",
        (w * 64.) as i32,
        (h * 64.) as i32
    )
    .unwrap();
    let dest = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(dest.join("fonts.rs"), out).unwrap();
}
